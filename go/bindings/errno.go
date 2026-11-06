package bindings

import "fmt"

// Errno is an error code returned by a SpacetimeDB host call.
// Compare with errors.Is against the sentinel values below.
type Errno uint16

// Host error codes, mirroring spacetimedb-primitives.
const (
	ErrHostCallFailure     Errno = 1
	ErrNotInTransaction    Errno = 2
	ErrBSATNDecode         Errno = 3
	ErrNoSuchTable         Errno = 4
	ErrNoSuchIndex         Errno = 5
	ErrNoSuchIter          Errno = 6
	ErrNoSuchBytes         Errno = 8
	ErrNoSpace             Errno = 9
	ErrWrongIndexAlgo      Errno = 10
	ErrBufferTooSmall      Errno = 11
	ErrUniqueAlreadyExists Errno = 12
	ErrIndexNotUnique      Errno = 14
	ErrNoSuchRow           Errno = 15
	ErrAutoIncOverflow     Errno = 16
)

var errnoMessages = map[Errno]string{
	ErrHostCallFailure:     "ABI called by host returned an error",
	ErrNotInTransaction:    "ABI call can only be made while in a transaction",
	ErrBSATNDecode:         "couldn't decode the BSATN to the expected type",
	ErrNoSuchTable:         "no such table",
	ErrNoSuchIndex:         "no such index",
	ErrNoSuchIter:          "the provided row iterator is not valid",
	ErrNoSuchBytes:         "the provided bytes source or sink is not valid",
	ErrNoSpace:             "the provided sink has no more space left",
	ErrWrongIndexAlgo:      "the index does not support range scans",
	ErrBufferTooSmall:      "the provided buffer is not large enough to store the data",
	ErrUniqueAlreadyExists: "value with given unique identifier already exists",
	ErrIndexNotUnique:      "the index was not unique",
	ErrNoSuchRow:           "the row was not found",
	ErrAutoIncOverflow:     "the auto-increment sequence overflowed",
}

// Error implements error.
func (e Errno) Error() string {
	if msg, ok := errnoMessages[e]; ok {
		return fmt.Sprintf("spacetimedb: %s (errno %d)", msg, uint16(e))
	}
	return fmt.Sprintf("spacetimedb: host error (errno %d)", uint16(e))
}
