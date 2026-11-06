package bindings

import (
	"fmt"
	"reflect"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// registry holds everything declared during package initialization.
// The host calls __describe_module__ after init, so declarations made in
// var initializers or init functions are all visible by then.
var registry struct {
	// typespace holds the named struct types: every table's row type, and the row
	// types of views. algType refs are positions in this slice.
	typespace  []typeEntry
	namedRefs  map[reflect.Type]uint32
	tables     []*tableSchema
	reducers   []*reducerSchema
	lifecycles []lifecycleBinding
	views      []*viewSchema // caller-specific views
	anonViews  []*viewSchema // views that don't know the caller
	procedures []*procedureSchema
}

type typeEntry struct {
	name   string
	goType reflect.Type
	typ    algType
}

// Raw V10 module definition constants. Tags are SATS enum variant indexes.
const (
	rawModuleDefV10Tag = 2

	sectionTypespace         = 0
	sectionTypes             = 1
	sectionTables            = 2
	sectionReducers          = 3
	sectionProcedures        = 4
	sectionViews             = 5
	sectionSchedules         = 6
	sectionLifeCycleReducers = 7
	sectionCaseConversion    = 9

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

	scheduled := scheduledTables()
	sections := 4 // typespace, types, tables, case conversion
	for _, present := range []bool{
		len(registry.reducers) > 0,
		len(registry.procedures) > 0,
		len(registry.views)+len(registry.anonViews) > 0,
		len(registry.lifecycles) > 0,
		len(scheduled) > 0,
	} {
		if present {
			sections++
		}
	}
	w.ArrayLen(sections)

	w.Tag(sectionTypespace)
	w.ArrayLen(len(registry.typespace))
	for _, e := range registry.typespace {
		e.typ.encode(w)
	}

	w.Tag(sectionTypes)
	w.ArrayLen(len(registry.typespace))
	for i, e := range registry.typespace {
		w.ArrayLen(0) // scope
		w.String(e.name)
		w.U32(uint32(i))
		// Fields keep declaration order, which differs from the host's default
		// element ordering, so the type must say it uses a custom one.
		w.Bool(true) // custom_ordering
	}

	w.Tag(sectionTables)
	w.ArrayLen(len(registry.tables))
	for _, t := range registry.tables {
		t.encode(w, t.typeRef)
	}

	if len(registry.reducers) > 0 {
		w.Tag(sectionReducers)
		w.ArrayLen(len(registry.reducers))
		for _, r := range registry.reducers {
			r.encode(w)
		}
	}

	if len(registry.procedures) > 0 {
		w.Tag(sectionProcedures)
		w.ArrayLen(len(registry.procedures))
		for _, p := range registry.procedures {
			p.encode(w)
		}
	}

	if len(registry.views)+len(registry.anonViews) > 0 {
		w.Tag(sectionViews)
		w.ArrayLen(len(registry.views) + len(registry.anonViews))
		for i, v := range registry.views {
			v.encode(w, uint32(i), false)
		}
		for i, v := range registry.anonViews {
			v.encode(w, uint32(i), true)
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
	// Reducers, procedures and views share one namespace of callable names.
	seenFns := map[string]string{}
	claim := func(kind, name string) error {
		if prev, ok := seenFns[name]; ok {
			return fmt.Errorf("spacetimedb: %s %q collides with a %s of the same name", kind, name, prev)
		}
		seenFns[name] = kind
		return nil
	}
	for _, r := range registry.reducers {
		if err := claim("reducer", r.name); err != nil {
			return err
		}
	}
	for _, p := range registry.procedures {
		if err := claim("procedure", p.name); err != nil {
			return err
		}
	}
	for _, v := range append(append([]*viewSchema{}, registry.views...), registry.anonViews...) {
		if err := claim("view", v.name); err != nil {
			return err
		}
	}
	for _, t := range scheduledTables() {
		if seenFns[t.schedule.reducer] != "reducer" {
			return fmt.Errorf("spacetimedb: table %q is scheduled to run unknown reducer %q", t.name, t.schedule.reducer)
		}
	}
	return nil
}

// resetRegistry clears all declarations. Only tests need it.
func resetRegistry() {
	registry.typespace = nil
	registry.namedRefs = nil
	registry.tables = nil
	registry.reducers = nil
	registry.lifecycles = nil
	registry.views = nil
	registry.anonViews = nil
	registry.procedures = nil
}
