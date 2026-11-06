package sdk

import (
	"fmt"
)

// tableCache mirrors the rows of one table that the active subscriptions cover.
// Overlapping subscriptions can deliver the same row twice, so each row is
// reference counted and only the first insert and last delete are visible.
type tableCache struct {
	rows map[string]*cachedRow
}

type cachedRow struct {
	data []byte
	refs int
}

// rowChange is a visible change to a table, ready to be delivered to listeners.
type rowChange struct {
	table    string
	row      []byte
	inserted bool
}

func (c *Connection) applyRows(rows queryRows, insert bool) ([]rowChange, error) {
	var changes []rowChange
	for table, list := range rows {
		got, err := c.applyRowList(table, list, insert)
		if err != nil {
			return nil, err
		}
		changes = append(changes, got...)
	}
	return changes, nil
}

func (c *Connection) applyRowList(table string, rows [][]byte, insert bool) ([]rowChange, error) {
	if len(rows) == 0 {
		return nil, nil
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	cache := c.caches[table]
	if cache == nil {
		cache = &tableCache{rows: map[string]*cachedRow{}}
		c.caches[table] = cache
	}
	var changes []rowChange
	for _, row := range rows {
		key := string(row)
		entry := cache.rows[key]
		if insert {
			if entry == nil {
				cache.rows[key] = &cachedRow{data: row, refs: 1}
				changes = append(changes, rowChange{table: table, row: row, inserted: true})
				continue
			}
			entry.refs++
			continue
		}
		if entry == nil {
			return nil, fmt.Errorf("sdk: server deleted a row from %q that is not in the local cache", table)
		}
		entry.refs--
		if entry.refs == 0 {
			delete(cache.rows, key)
			changes = append(changes, rowChange{table: table, row: row, inserted: false})
		}
	}
	return changes, nil
}

// fire queues listener callbacks for changes. State is already updated, so a
// callback that reads the table sees the post-transaction contents.
func (c *Connection) fire(changes []rowChange) {
	if len(changes) == 0 {
		return
	}
	c.mu.Lock()
	type delivery struct {
		fn  rowListener
		row rowChange
	}
	var deliveries []delivery
	for _, ch := range changes {
		for _, fn := range c.listeners[ch.table] {
			deliveries = append(deliveries, delivery{fn: fn, row: ch})
		}
	}
	c.mu.Unlock()
	if len(deliveries) == 0 {
		return
	}
	c.emit(func() {
		for _, d := range deliveries {
			if err := d.fn(d.row.row, d.row.inserted); err != nil {
				c.fail(err)
				return
			}
		}
	})
}

// fail ends the connection because the local schema doesn't match the server's.
func (c *Connection) fail(err error) {
	c.shutdown(err)
	_ = c.ws.CloseNow()
}

func (c *Connection) addListener(table string, fn rowListener) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.listeners[table] = append(c.listeners[table], fn)
}

// cachedRows returns copies of the cached rows of a table, in no particular order.
func (c *Connection) cachedRows(table string) [][]byte {
	c.mu.Lock()
	defer c.mu.Unlock()
	cache := c.caches[table]
	if cache == nil {
		return nil
	}
	out := make([][]byte, 0, len(cache.rows))
	for _, e := range cache.rows {
		out = append(out, e.data)
	}
	return out
}
