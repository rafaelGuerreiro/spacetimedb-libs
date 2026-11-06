package bindings

// tableID and indexID are host-assigned handles that are only valid for one module instance.
type (
	tableID uint32
	indexID uint32
)

// host is the SpacetimeDB host ABI (spacetime_10.x) as the rest of the package sees it.
// The TinyGo build implements it with wasm imports; native tests use a fake.
type host interface {
	tableIDFromName(name string) (tableID, error)
	indexIDFromName(name string) (indexID, error)
	// insert stores row. It returns only the generated sequence values, as a BSATN product.
	insert(table tableID, row []byte) ([]byte, error)
	// update replaces the row matching row's value in the given unique index.
	// Like insert, it returns only the generated sequence values.
	update(table tableID, index indexID, row []byte) ([]byte, error)
	// scanTable returns all rows of the table as concatenated BSATN.
	scanTable(table tableID) ([]byte, error)
	// scanIndexPoint returns the rows whose index key equals point, as concatenated BSATN.
	scanIndexPoint(index indexID, point []byte) ([]byte, error)
	deleteByIndexPoint(index indexID, point []byte) (uint32, error)
	// scanIndexRange returns the rows whose first prefixElems columns equal prefix and whose
	// next column lies between the BSATN-encoded bounds, as concatenated BSATN.
	scanIndexRange(index indexID, prefix []byte, prefixElems uint16, lower, upper []byte) ([]byte, error)
	deleteByIndexRange(index indexID, prefix []byte, prefixElems uint16, lower, upper []byte) (uint32, error)
	rowCount(table tableID) (uint64, error)
	readSource(source uint32) ([]byte, error)
	writeSink(sink uint32, data []byte) error
	// startTx opens a mutable transaction for a procedure and returns its timestamp.
	startTx() (int64, error)
	commitTx() error
	abortTx() error
	// moduleIdentity returns the identity of this database, as little-endian bytes.
	moduleIdentity() [32]byte
	log(level LogLevel, message string)
}

// sys is the active host. host_tinygo.go replaces it when built for SpacetimeDB.
var sys host = unavailableHost{}

// unavailableHost fails loudly when module code runs outside a SpacetimeDB host.
type unavailableHost struct{}

const unavailableMessage = "spacetimedb bindings: host ABI is only available when built with TinyGo for wasm"

func (unavailableHost) tableIDFromName(string) (tableID, error) { panic(unavailableMessage) }
func (unavailableHost) indexIDFromName(string) (indexID, error) { panic(unavailableMessage) }
func (unavailableHost) insert(tableID, []byte) ([]byte, error)  { panic(unavailableMessage) }
func (unavailableHost) update(tableID, indexID, []byte) ([]byte, error) {
	panic(unavailableMessage)
}
func (unavailableHost) scanTable(tableID) ([]byte, error)              { panic(unavailableMessage) }
func (unavailableHost) scanIndexPoint(indexID, []byte) ([]byte, error) { panic(unavailableMessage) }
func (unavailableHost) deleteByIndexPoint(indexID, []byte) (uint32, error) {
	panic(unavailableMessage)
}
func (unavailableHost) scanIndexRange(indexID, []byte, uint16, []byte, []byte) ([]byte, error) {
	panic(unavailableMessage)
}
func (unavailableHost) deleteByIndexRange(indexID, []byte, uint16, []byte, []byte) (uint32, error) {
	panic(unavailableMessage)
}
func (unavailableHost) rowCount(tableID) (uint64, error)  { panic(unavailableMessage) }
func (unavailableHost) readSource(uint32) ([]byte, error) { panic(unavailableMessage) }
func (unavailableHost) writeSink(uint32, []byte) error    { panic(unavailableMessage) }
func (unavailableHost) startTx() (int64, error)           { panic(unavailableMessage) }
func (unavailableHost) commitTx() error                   { panic(unavailableMessage) }
func (unavailableHost) abortTx() error                    { panic(unavailableMessage) }
func (unavailableHost) moduleIdentity() [32]byte          { panic(unavailableMessage) }
func (unavailableHost) log(LogLevel, string)              { panic(unavailableMessage) }
