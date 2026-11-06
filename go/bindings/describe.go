package bindings

import (
	"fmt"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// senderIdentity rebuilds the caller identity from the four u64 halves the host passes.
// Each half holds eight little-endian bytes of the identity.
func senderIdentity(parts [4]uint64) bsatn.Identity {
	var id bsatn.Identity
	for i, p := range parts {
		for b := 0; b < 8; b++ {
			id[i*8+b] = byte(p >> (8 * b))
		}
	}
	return id
}

// connectionID rebuilds the connection id. The all-zero id means "no connection".
func connectionID(lo, hi uint64) *bsatn.ConnectionID {
	var id bsatn.ConnectionID
	for b := 0; b < 8; b++ {
		id[b] = byte(lo >> (8 * b))
		id[8+b] = byte(hi >> (8 * b))
	}
	if id.IsZero() {
		return nil
	}
	return &id
}

// describe writes the module definition to the host sink.
func describe(sink uint32) {
	def, err := encodeModuleDef()
	if err != nil {
		panic(err.Error())
	}
	if err := sys.writeSink(sink, def); err != nil {
		panic(fmt.Sprintf("spacetimedb: write module definition: %v", err))
	}
}

// callReducer is the body of the __call_reducer__ export.
// It returns 0 on success, or ErrHostCallFailure after writing the error message to errSink.
func callReducer(id uint32, sender [4]uint64, connLo, connHi, timestamp uint64, args, errSink uint32) int32 {
	ctx := &ReducerContext{
		Sender:       senderIdentity(sender),
		ConnectionID: connectionID(connLo, connHi),
		Timestamp:    bsatn.Timestamp(int64(timestamp)),
	}
	payload, err := readArgs(args)
	if err == nil {
		err = dispatchReducer(int(id), ctx, payload)
	}
	if err == nil {
		return 0
	}
	if werr := sys.writeSink(errSink, []byte(err.Error())); werr != nil {
		panic(fmt.Sprintf("spacetimedb: report reducer error %q: %v", err, werr))
	}
	return int32(ErrHostCallFailure)
}

// readArgs reads the reducer arguments. Source 0 means the reducer takes no arguments.
func readArgs(source uint32) ([]byte, error) {
	if source == 0 {
		return nil, nil
	}
	data, err := sys.readSource(source)
	if err != nil {
		return nil, fmt.Errorf("spacetimedb: read reducer arguments: %w", err)
	}
	return data, nil
}
