package bindings

import (
	"fmt"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// registry holds everything declared during package initialization.
// The host calls __describe_module__ after init, so declarations made in
// var initializers or init functions are all visible by then.
var registry struct {
	tables     []*tableSchema
	reducers   []*reducerSchema
	lifecycles []lifecycleBinding
}

// Raw V10 module definition constants. Tags are SATS enum variant indexes.
const (
	rawModuleDefV10Tag = 2

	sectionTypespace         = 0
	sectionTypes             = 1
	sectionTables            = 2
	sectionReducers          = 3
	sectionLifeCycleReducers = 7
	sectionCaseConversion    = 9
	sectionSchedules         = 6

	caseConversionNone = 0

	tableTypeUser     = 1
	tableAccessPublic = 0
	tableAccessPriv   = 1

	indexAlgorithmBTree = 0
	constraintUnique    = 0

	visibilityPrivate        = 0
	visibilityClientCallable = 1
)

// encodeModuleDef serializes the registry as a BSATN RawModuleDef::V10.
func encodeModuleDef() ([]byte, error) {
	if err := validateRegistry(); err != nil {
		return nil, err
	}
	w := bsatn.NewWriter(512)
	w.Tag(rawModuleDefV10Tag)

	sections := 4 // typespace, types, tables, case conversion
	if len(registry.reducers) > 0 {
		sections++
	}
	if len(registry.lifecycles) > 0 {
		sections++
	}
	scheduled := scheduledTables()
	if len(scheduled) > 0 {
		sections++
	}
	w.ArrayLen(sections)

	w.Tag(sectionTypespace)
	w.ArrayLen(len(registry.tables))
	for _, t := range registry.tables {
		product(t.columns...).encode(w)
	}

	w.Tag(sectionTypes)
	w.ArrayLen(len(registry.tables))
	for i, t := range registry.tables {
		w.ArrayLen(0) // scope
		w.String(t.name)
		w.U32(uint32(i))
		// Columns keep declaration order, which differs from the host's default
		// element ordering, so the type must say it uses a custom one.
		w.Bool(true) // custom_ordering
	}

	w.Tag(sectionTables)
	w.ArrayLen(len(registry.tables))
	for i, t := range registry.tables {
		t.encode(w, uint32(i))
	}

	if len(registry.reducers) > 0 {
		w.Tag(sectionReducers)
		w.ArrayLen(len(registry.reducers))
		for _, r := range registry.reducers {
			r.encode(w)
		}
	}

	if len(registry.lifecycles) > 0 {
		w.Tag(sectionLifeCycleReducers)
		w.ArrayLen(len(registry.lifecycles))
		for _, l := range registry.lifecycles {
			w.Tag(uint8(l.kind))
			w.String(registry.reducers[l.reducer].name)
		}
	}

	if len(scheduled) > 0 {
		w.Tag(sectionSchedules)
		w.ArrayLen(len(scheduled))
		for _, t := range scheduled {
			w.None() // source_name
			w.String(t.name)
			w.U16(uint16(t.schedule.column))
			w.String(t.schedule.reducer)
		}
	}

	// Names are used verbatim. Without this, SpacetimeDB 2.x would snake_case them.
	w.Tag(sectionCaseConversion)
	w.Tag(caseConversionNone)
	return w.Bytes(), nil
}

func scheduledTables() []*tableSchema {
	var out []*tableSchema
	for _, t := range registry.tables {
		if t.schedule != nil {
			out = append(out, t)
		}
	}
	return out
}

func validateRegistry() error {
	seenTables := map[string]bool{}
	for _, t := range registry.tables {
		if seenTables[t.name] {
			return fmt.Errorf("spacetimedb: table %q is registered twice", t.name)
		}
		seenTables[t.name] = true
	}
	seenReducers := map[string]bool{}
	for _, r := range registry.reducers {
		if seenReducers[r.name] {
			return fmt.Errorf("spacetimedb: reducer %q is registered twice", r.name)
		}
		seenReducers[r.name] = true
	}
	for _, t := range scheduledTables() {
		if !seenReducers[t.schedule.reducer] {
			return fmt.Errorf("spacetimedb: table %q is scheduled to run unknown reducer %q", t.name, t.schedule.reducer)
		}
	}
	return nil
}

// resetRegistry clears all declarations. Only tests need it.
func resetRegistry() {
	registry.tables = nil
	registry.reducers = nil
	registry.lifecycles = nil
}
