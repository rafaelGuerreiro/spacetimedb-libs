package bindings

import "fmt"

// LogLevel is the severity of a module log line.
type LogLevel uint8

// Log levels understood by the host.
const (
	LogError LogLevel = 0
	LogWarn  LogLevel = 1
	LogInfo  LogLevel = 2
	LogDebug LogLevel = 3
	LogTrace LogLevel = 4
)

// Logf writes a formatted line to the module's log, visible with `spacetime logs`.
func Logf(level LogLevel, format string, args ...any) {
	sys.log(level, fmt.Sprintf(format, args...))
}
