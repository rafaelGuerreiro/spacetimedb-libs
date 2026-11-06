package sdk

import (
	"bytes"
	"compress/gzip"
	"errors"
	"fmt"
	"io"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// Wire protocol "v2.bsatn.spacetimedb". Tags are SATS enum variant indexes
// from spacetimedb-client-api-messages.
const (
	subprotocol = "v2.bsatn.spacetimedb"

	clientSubscribe     = 0
	clientUnsubscribe   = 1
	clientOneOffQuery   = 2
	clientCallReducer   = 3
	clientCallProcedure = 4

	serverInitialConnection  = 0
	serverSubscribeApplied   = 1
	serverUnsubscribeApplied = 2
	serverSubscriptionError  = 3
	serverTransactionUpdate  = 4
	serverOneOffQueryResult  = 5
	serverReducerResult      = 6
	serverProcedureResult    = 7

	compressionNone   = 0
	compressionBrotli = 1
	compressionGzip   = 2

	procedureReturned      = 0
	procedureInternalError = 1

	reducerOutcomeOk            = 0
	reducerOutcomeOkEmpty       = 1
	reducerOutcomeErr           = 2
	reducerOutcomeInternalError = 3

	tableRowsPersistent = 0
	tableRowsEvent      = 1

	rowSizeFixed   = 0
	rowSizeOffsets = 1
)

// errUnsupportedCompression reports a server message compressed with a scheme this SDK can't read.
var errUnsupportedCompression = errors.New("sdk: unsupported message compression")

// decompress strips the compression tag byte and inflates the payload.
// Connect asks for uncompressed messages, so only a misbehaving server sends anything else.
func decompress(raw []byte) ([]byte, error) {
	if len(raw) == 0 {
		return nil, errors.New("sdk: empty server message")
	}
	switch raw[0] {
	case compressionNone:
		return raw[1:], nil
	case compressionGzip:
		zr, err := gzip.NewReader(bytes.NewReader(raw[1:]))
		if err != nil {
			return nil, fmt.Errorf("sdk: open gzip message: %w", err)
		}
		defer zr.Close()
		out, err := io.ReadAll(zr)
		if err != nil {
			return nil, fmt.Errorf("sdk: inflate gzip message: %w", err)
		}
		return out, nil
	case compressionBrotli:
		return nil, fmt.Errorf("%w: brotli", errUnsupportedCompression)
	default:
		return nil, fmt.Errorf("%w: tag %d", errUnsupportedCompression, raw[0])
	}
}

// queryRows is the set of rows a subscription or one-off query returned, per table.
type queryRows map[string][][]byte

// tableUpdate holds the row changes for one table in a transaction.
type tableUpdate struct {
	table   string
	inserts [][]byte
	deletes [][]byte
}

type serverMessage struct {
	tag uint8

	// InitialConnection
	identity     bsatn.Identity
	connectionID bsatn.ConnectionID
	token        string

	// Shared by replies that echo a request.
	requestID    uint32
	hasRequestID bool
	querySetID   uint32

	rows    queryRows       // SubscribeApplied, UnsubscribeApplied, OneOffQueryResult
	updates []tableUpdate   // TransactionUpdate, or the update inside ReducerResult
	errText string          // SubscriptionError, OneOffQueryResult error, internal reducer error
	reducer *reducerOutcome // ReducerResult

	// ProcedureResult: the BSATN return value, or errText for an internal error.
	procedureReturned []byte
	procedureFailed   bool
}

type reducerOutcome struct {
	kind     uint8
	returned []byte // BSATN of the reducer's return value, for Ok
	errBytes []byte // BSATN of the reducer's error value, for Err
}

func decodeServerMessage(raw []byte) (serverMessage, error) {
	data, err := decompress(raw)
	if err != nil {
		return serverMessage{}, err
	}
	r := bsatn.NewReader(data)
	msg := serverMessage{tag: r.Tag()}
	switch msg.tag {
	case serverInitialConnection:
		msg.identity = r.Identity()
		msg.connectionID = r.ConnectionID()
		msg.token = r.String()
	case serverSubscribeApplied:
		msg.requestID, msg.hasRequestID = r.U32(), true
		msg.querySetID = r.U32()
		msg.rows = readQueryRows(r)
	case serverUnsubscribeApplied:
		msg.requestID, msg.hasRequestID = r.U32(), true
		msg.querySetID = r.U32()
		if r.OptionIsSome() {
			msg.rows = readQueryRows(r)
		}
	case serverSubscriptionError:
		if r.OptionIsSome() {
			msg.requestID, msg.hasRequestID = r.U32(), true
		}
		msg.querySetID = r.U32()
		msg.errText = r.String()
	case serverTransactionUpdate:
		msg.updates = readTransactionUpdate(r)
	case serverOneOffQueryResult:
		msg.requestID, msg.hasRequestID = r.U32(), true
		readOneOffResult(r, &msg)
	case serverReducerResult:
		msg.requestID, msg.hasRequestID = r.U32(), true
		_ = r.Timestamp()
		msg.reducer = readReducerOutcome(r, &msg)
	case serverProcedureResult:
		readProcedureResult(r, &msg)
	default:
		return serverMessage{}, fmt.Errorf("sdk: unsupported server message tag %d", msg.tag)
	}
	r.ExpectEOF()
	if err := r.Err(); err != nil {
		return serverMessage{}, fmt.Errorf("sdk: decode server message (tag %d): %w", msg.tag, err)
	}
	return msg, nil
}

// readProcedureResult reads a ProcedureResult, whose request id comes last.
func readProcedureResult(r *bsatn.Reader, msg *serverMessage) {
	switch tag := r.Tag(); tag {
	case procedureReturned:
		msg.procedureReturned = copyBytes(r.ByteSlice())
	case procedureInternalError:
		msg.procedureFailed = true
		msg.errText = r.String()
	default:
		r.Fail(fmt.Errorf("invalid procedure status tag %d", tag))
	}
	_ = r.Timestamp()
	_ = r.TimeDuration()
	msg.requestID, msg.hasRequestID = r.U32(), true
}

func readOneOffResult(r *bsatn.Reader, msg *serverMessage) {
	// Result<QueryRows, String>: Ok is variant 0, Err is variant 1.
	switch tag := r.Tag(); tag {
	case 0:
		msg.rows = readQueryRows(r)
	case 1:
		msg.errText = r.String()
	default:
		r.Fail(fmt.Errorf("invalid result tag %d", tag))
	}
}

func readReducerOutcome(r *bsatn.Reader, msg *serverMessage) *reducerOutcome {
	out := &reducerOutcome{kind: r.Tag()}
	switch out.kind {
	case reducerOutcomeOk:
		out.returned = copyBytes(r.ByteSlice())
		msg.updates = readTransactionUpdate(r)
	case reducerOutcomeOkEmpty:
	case reducerOutcomeErr:
		out.errBytes = copyBytes(r.ByteSlice())
	case reducerOutcomeInternalError:
		msg.errText = r.String()
	default:
		r.Fail(fmt.Errorf("invalid reducer outcome tag %d", out.kind))
	}
	return out
}

func readQueryRows(r *bsatn.Reader) queryRows {
	out := queryRows{}
	n := r.ArrayLen()
	for i := 0; i < n && r.Err() == nil; i++ {
		table := r.String()
		out[table] = append(out[table], readRowList(r)...)
	}
	return out
}

func readTransactionUpdate(r *bsatn.Reader) []tableUpdate {
	var out []tableUpdate
	sets := r.ArrayLen()
	for i := 0; i < sets && r.Err() == nil; i++ {
		_ = r.U32() // query_set_id
		tables := r.ArrayLen()
		for j := 0; j < tables && r.Err() == nil; j++ {
			table := r.String()
			up := tableUpdate{table: table}
			variants := r.ArrayLen()
			for k := 0; k < variants && r.Err() == nil; k++ {
				switch tag := r.Tag(); tag {
				case tableRowsPersistent:
					up.inserts = append(up.inserts, readRowList(r)...)
					up.deletes = append(up.deletes, readRowList(r)...)
				case tableRowsEvent:
					// Event rows are transient: they are never stored, so there is nothing to cache.
					_ = readRowList(r)
				default:
					r.Fail(fmt.Errorf("invalid table update tag %d", tag))
				}
			}
			out = append(out, up)
		}
	}
	return out
}

// readRowList reads a BsatnRowList and splits it into individual row encodings.
func readRowList(r *bsatn.Reader) [][]byte {
	var fixed uint16
	var offsets []uint64
	switch tag := r.Tag(); tag {
	case rowSizeFixed:
		fixed = r.U16()
	case rowSizeOffsets:
		n := r.ArrayLen()
		for i := 0; i < n && r.Err() == nil; i++ {
			offsets = append(offsets, r.U64())
		}
	default:
		r.Fail(fmt.Errorf("invalid row size hint tag %d", tag))
		return nil
	}
	data := r.ByteSlice()
	if r.Err() != nil {
		return nil
	}
	rows, err := splitRows(fixed, offsets, data)
	if err != nil {
		r.Fail(err)
		return nil
	}
	return rows
}

func splitRows(fixed uint16, offsets []uint64, data []byte) ([][]byte, error) {
	var rows [][]byte
	if offsets == nil {
		if fixed == 0 {
			if len(data) != 0 {
				return nil, errors.New("sdk: row list has data but a zero fixed row size")
			}
			return nil, nil
		}
		size := int(fixed)
		if len(data)%size != 0 {
			return nil, fmt.Errorf("sdk: row data length %d is not a multiple of row size %d", len(data), size)
		}
		for off := 0; off < len(data); off += size {
			rows = append(rows, copyBytes(data[off:off+size]))
		}
		return rows, nil
	}
	for i, start := range offsets {
		end := uint64(len(data))
		if i+1 < len(offsets) {
			end = offsets[i+1]
		}
		if start > end || end > uint64(len(data)) {
			return nil, fmt.Errorf("sdk: row offsets [%d,%d) are outside %d bytes of row data", start, end, len(data))
		}
		rows = append(rows, copyBytes(data[start:end]))
	}
	return rows, nil
}

func copyBytes(b []byte) []byte { return append([]byte(nil), b...) }

func encodeSubscribe(requestID, querySetID uint32, queries []string) []byte {
	w := bsatn.NewWriter(64)
	w.Tag(clientSubscribe)
	w.U32(requestID)
	w.U32(querySetID)
	w.ArrayLen(len(queries))
	for _, q := range queries {
		w.String(q)
	}
	return w.Bytes()
}

func encodeUnsubscribe(requestID, querySetID uint32) []byte {
	w := bsatn.NewWriter(16)
	w.Tag(clientUnsubscribe)
	w.U32(requestID)
	w.U32(querySetID)
	w.U8(0) // UnsubscribeFlags::Default
	return w.Bytes()
}

func encodeOneOffQuery(requestID uint32, query string) []byte {
	w := bsatn.NewWriter(32)
	w.Tag(clientOneOffQuery)
	w.U32(requestID)
	w.String(query)
	return w.Bytes()
}

func encodeCallReducer(requestID uint32, reducer string, args []byte) []byte {
	w := bsatn.NewWriter(32 + len(args))
	w.Tag(clientCallReducer)
	w.U32(requestID)
	w.U8(0) // CallReducerFlags::Default
	w.String(reducer)
	w.ByteSlice(args)
	return w.Bytes()
}

func encodeCallProcedure(requestID uint32, procedure string, args []byte) []byte {
	w := bsatn.NewWriter(32 + len(args))
	w.Tag(clientCallProcedure)
	w.U32(requestID)
	w.U8(0) // CallProcedureFlags::Default
	w.String(procedure)
	w.ByteSlice(args)
	return w.Bytes()
}
