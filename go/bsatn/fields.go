package bsatn

import (
	"fmt"
	"reflect"
	"strings"
	"sync"
	"unicode"
)

// tagKey is the struct tag that configures how a field maps to a SpacetimeDB column.
//
//	ID   uint64 `stdb:"primary_key,auto_inc"`
//	Name string `stdb:"name=display_name,unique"`
//	Skip string `stdb:"-"`
const tagKey = "stdb"

// FieldInfo describes one encoded struct field.
type FieldInfo struct {
	// Index is the position in the Go struct, for reflect.Value.Field.
	Index int
	// Name is the column or parameter name: the `name=` tag option, or the snake_case Go name.
	Name string
	Type reflect.Type
	// Options are the tag options other than `name=`, such as "primary_key".
	Options []string
}

// Has reports whether the field's tag carries option.
func (f FieldInfo) Has(option string) bool {
	for _, o := range f.Options {
		if o == option {
			return true
		}
	}
	return false
}

var fieldCache sync.Map // reflect.Type -> []FieldInfo

// StructFields returns the encoded fields of struct type t in declaration order.
// Unexported fields and fields tagged `stdb:"-"` are skipped. Both the codec and the
// schema builders use it, so they always agree on field order.
func StructFields(t reflect.Type) []FieldInfo {
	if t.Kind() != reflect.Struct {
		panic(fmt.Sprintf("bsatn: StructFields called with non-struct type %s", t))
	}
	if cached, ok := fieldCache.Load(t); ok {
		return cached.([]FieldInfo)
	}
	var fields []FieldInfo
	for i := 0; i < t.NumField(); i++ {
		sf := t.Field(i)
		if sf.PkgPath != "" { // unexported
			continue
		}
		tag := sf.Tag.Get(tagKey)
		if tag == "-" {
			continue
		}
		info := FieldInfo{Index: i, Name: SnakeCase(sf.Name), Type: sf.Type}
		for _, opt := range strings.Split(tag, ",") {
			opt = strings.TrimSpace(opt)
			switch {
			case opt == "":
			case strings.HasPrefix(opt, "name="):
				info.Name = strings.TrimPrefix(opt, "name=")
			default:
				info.Options = append(info.Options, opt)
			}
		}
		fields = append(fields, info)
	}
	fieldCache.Store(t, fields)
	return fields
}

// SnakeCase converts a Go identifier to snake_case: "JoinedAt" becomes "joined_at",
// and acronyms stay together, so "UserID" becomes "user_id" and "HTTPServer" becomes "http_server".
func SnakeCase(name string) string {
	runes := []rune(name)
	var b strings.Builder
	for i, r := range runes {
		if unicode.IsUpper(r) && i > 0 {
			prev := runes[i-1]
			nextIsLower := i+1 < len(runes) && unicode.IsLower(runes[i+1])
			if unicode.IsLower(prev) || unicode.IsDigit(prev) || (unicode.IsUpper(prev) && nextIsLower) {
				b.WriteByte('_')
			}
		}
		b.WriteRune(unicode.ToLower(r))
	}
	return b.String()
}
