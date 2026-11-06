// Package sdk is a SpacetimeDB client for Go. It speaks the v2 BSATN websocket
// protocol: connect to a database, subscribe to SQL queries, mirror the matching
// rows in a local cache, and call reducers.
//
// Row types are decoded by functions you provide, so the SDK needs no code
// generation and no reflection.
package sdk

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"strings"
	"sync"

	"github.com/coder/websocket"

	"github.com/rafaelGuerreiro/spacetimedb-libs/go/bsatn"
)

// maxMessageBytes bounds a single server message. The websocket library's
// default of 32 KiB is far too small for an initial subscription snapshot.
const maxMessageBytes = 256 << 20

// eventQueueSize is how many callbacks may wait before the reader applies backpressure.
const eventQueueSize = 256

// ErrClosed is returned by calls made on, or interrupted by, a closed connection.
var ErrClosed = errors.New("sdk: connection closed")

// Options configures Connect.
type Options struct {
	// Host is the server base URL, such as "http://localhost:3000" or "wss://maincloud.spacetimedb.com".
	// http and https are mapped to ws and wss.
	Host string
	// Database is the database name or identity.
	Database string
	// Token is an auth token from an earlier connection. Leave empty for a new anonymous identity.
	Token string
	// HTTPClient optionally replaces the client used for the websocket handshake.
	HTTPClient *http.Client
}

// Connection is a live connection to a database. It is safe for concurrent use.
//
// Row callbacks run on one dedicated goroutine, in server order, so they may call
// Connection methods and may block briefly without stalling the network reader.
type Connection struct {
	ws *websocket.Conn

	identity     bsatn.Identity
	connectionID bsatn.ConnectionID
	token        string

	writeMu sync.Mutex

	mu           sync.Mutex
	nextRequest  uint32
	nextQuerySet uint32
	pending      map[uint32]chan serverMessage
	subs         map[uint32]*Subscription
	caches       map[string]*tableCache
	listeners    map[string][]rowListener
	closeErr     error

	events chan func()
	done   chan struct{}
}

// rowListener receives raw row changes for one table.
type rowListener func(row []byte, inserted bool) error

// Connect dials the database and waits for the server's handshake, which carries
// the connection's identity and token. The returned connection is closed when ctx
// is cancelled during Connect, or when Close is called.
func Connect(ctx context.Context, opts Options) (*Connection, error) {
	endpoint, err := subscribeURL(opts.Host, opts.Database)
	if err != nil {
		return nil, err
	}
	header := http.Header{}
	if opts.Token != "" {
		header.Set("Authorization", "Bearer "+opts.Token)
	}
	ws, resp, err := websocket.Dial(ctx, endpoint, &websocket.DialOptions{
		Subprotocols: []string{subprotocol},
		HTTPHeader:   header,
		HTTPClient:   opts.HTTPClient,
	})
	if err != nil {
		return nil, fmt.Errorf("sdk: connect to %s: %w%s", endpoint, err, responseHint(resp))
	}
	ws.SetReadLimit(maxMessageBytes)

	c := &Connection{
		ws:        ws,
		pending:   map[uint32]chan serverMessage{},
		subs:      map[uint32]*Subscription{},
		caches:    map[string]*tableCache{},
		listeners: map[string][]rowListener{},
		events:    make(chan func(), eventQueueSize),
		done:      make(chan struct{}),
	}
	if err := c.awaitInitialConnection(ctx); err != nil {
		_ = ws.CloseNow()
		return nil, err
	}
	go c.runEvents()
	go c.readLoop()
	return c, nil
}

func responseHint(resp *http.Response) string {
	if resp == nil {
		return ""
	}
	return fmt.Sprintf(" (HTTP %s)", resp.Status)
}

// subscribeURL builds /v1/database/<name>/subscribe. Compression is disabled
// because the standard library can't decode brotli, the server's default.
func subscribeURL(host, database string) (string, error) {
	if database == "" {
		return "", errors.New("sdk: Options.Database must not be empty")
	}
	u, err := url.Parse(host)
	if err != nil || u.Host == "" {
		return "", fmt.Errorf("sdk: invalid host %q: want a URL like http://localhost:3000", host)
	}
	switch u.Scheme {
	case "http", "ws":
		u.Scheme = "ws"
	case "https", "wss":
		u.Scheme = "wss"
	default:
		return "", fmt.Errorf("sdk: host %q has unsupported scheme %q", host, u.Scheme)
	}
	// Path is stored unescaped; URL.String escapes it.
	u.Path = strings.TrimRight(u.Path, "/") + "/v1/database/" + database + "/subscribe"
	u.RawQuery = "compression=None"
	return u.String(), nil
}

func (c *Connection) awaitInitialConnection(ctx context.Context) error {
	_, raw, err := c.ws.Read(ctx)
	if err != nil {
		return fmt.Errorf("sdk: wait for initial connection message: %w", err)
	}
	msg, err := decodeServerMessage(raw)
	if err != nil {
		return err
	}
	if msg.tag != serverInitialConnection {
		return fmt.Errorf("sdk: first server message has tag %d, want InitialConnection", msg.tag)
	}
	c.identity, c.connectionID, c.token = msg.identity, msg.connectionID, msg.token
	return nil
}

// Identity returns this connection's identity.
func (c *Connection) Identity() bsatn.Identity { return c.identity }

// ConnectionID returns the server-assigned id of this connection.
func (c *Connection) ConnectionID() bsatn.ConnectionID { return c.connectionID }

// Token returns the auth token. Pass it as Options.Token to reconnect with the same identity.
func (c *Connection) Token() string { return c.token }

// Done is closed when the connection ends, whether by Close or by failure.
func (c *Connection) Done() <-chan struct{} { return c.done }

// Err returns why the connection ended, or nil while it is open or after a clean Close.
func (c *Connection) Err() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if errors.Is(c.closeErr, ErrClosed) {
		return nil
	}
	return c.closeErr
}

// Close ends the connection and waits for the background goroutines to stop.
func (c *Connection) Close() error {
	c.shutdown(ErrClosed)
	err := c.ws.Close(websocket.StatusNormalClosure, "")
	<-c.done
	if err != nil && !isExpectedClose(err) {
		return fmt.Errorf("sdk: close connection: %w", err)
	}
	return nil
}

func isExpectedClose(err error) bool {
	return websocket.CloseStatus(err) == websocket.StatusNormalClosure || errors.Is(err, net.ErrClosed)
}

// shutdown records the first failure and wakes every waiter.
func (c *Connection) shutdown(cause error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closeErr == nil {
		c.closeErr = cause
	}
	for id, ch := range c.pending {
		close(ch)
		delete(c.pending, id)
	}
}

func (c *Connection) failure() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closeErr == nil {
		return ErrClosed
	}
	if errors.Is(c.closeErr, ErrClosed) {
		return ErrClosed
	}
	return fmt.Errorf("%w: %w", ErrClosed, c.closeErr)
}

func (c *Connection) readLoop() {
	defer close(c.done)
	defer close(c.events)
	for {
		_, raw, err := c.ws.Read(context.Background())
		if err != nil {
			c.shutdown(fmt.Errorf("sdk: read from server: %w", err))
			return
		}
		msg, err := decodeServerMessage(raw)
		if err == nil {
			err = c.handle(msg)
		}
		if err != nil {
			c.shutdown(err)
			_ = c.ws.Close(websocket.StatusProtocolError, "invalid server message")
			return
		}
	}
}

// runEvents runs queued callbacks until the reader closes the queue.
func (c *Connection) runEvents() {
	for fn := range c.events {
		fn()
	}
}

func (c *Connection) emit(fn func()) { c.events <- fn }

// handle applies a server message to local state, then queues callbacks.
func (c *Connection) handle(msg serverMessage) error {
	switch msg.tag {
	case serverInitialConnection:
		return errors.New("sdk: unexpected second InitialConnection message")
	case serverSubscribeApplied:
		changes, err := c.applyRows(msg.rows, true)
		if err != nil {
			return err
		}
		c.fire(changes)
		c.resolve(msg)
	case serverUnsubscribeApplied:
		changes, err := c.applyRows(msg.rows, false)
		if err != nil {
			return err
		}
		c.fire(changes)
		c.resolve(msg)
	case serverSubscriptionError:
		c.handleSubscriptionError(msg)
	case serverTransactionUpdate:
		return c.applyTransaction(msg.updates)
	case serverReducerResult:
		if err := c.applyTransaction(msg.updates); err != nil {
			return err
		}
		c.resolve(msg)
	case serverOneOffQueryResult, serverProcedureResult:
		c.resolve(msg)
	}
	return nil
}

func (c *Connection) applyTransaction(updates []tableUpdate) error {
	var all []rowChange
	for _, up := range updates {
		deletes, err := c.applyRowList(up.table, up.deletes, false)
		if err != nil {
			return err
		}
		inserts, err := c.applyRowList(up.table, up.inserts, true)
		if err != nil {
			return err
		}
		all = append(append(all, deletes...), inserts...)
	}
	c.fire(all)
	return nil
}

func (c *Connection) handleSubscriptionError(msg serverMessage) {
	err := &SubscriptionError{Message: msg.errText}
	if msg.hasRequestID && c.resolveWith(msg) {
		return
	}
	c.mu.Lock()
	sub := c.subs[msg.querySetID]
	delete(c.subs, msg.querySetID)
	c.mu.Unlock()
	if sub != nil {
		sub.fail(err)
	}
}

// resolve delivers a reply to the request waiting for it.
func (c *Connection) resolve(msg serverMessage) { c.resolveWith(msg) }

func (c *Connection) resolveWith(msg serverMessage) bool {
	if !msg.hasRequestID {
		return false
	}
	c.mu.Lock()
	ch, ok := c.pending[msg.requestID]
	delete(c.pending, msg.requestID)
	c.mu.Unlock()
	if ok {
		ch <- msg
	}
	return ok
}

// request sends the message built for a fresh request id and waits for its reply.
func (c *Connection) request(ctx context.Context, build func(requestID uint32) []byte) (serverMessage, error) {
	ch := make(chan serverMessage, 1)
	c.mu.Lock()
	if c.closeErr != nil {
		c.mu.Unlock()
		return serverMessage{}, c.failure()
	}
	c.nextRequest++
	id := c.nextRequest
	c.pending[id] = ch
	c.mu.Unlock()

	if err := c.write(ctx, build(id)); err != nil {
		c.forget(id)
		return serverMessage{}, err
	}
	select {
	case msg, ok := <-ch:
		if !ok {
			return serverMessage{}, c.failure()
		}
		return msg, nil
	case <-ctx.Done():
		c.forget(id)
		return serverMessage{}, ctx.Err()
	}
}

func (c *Connection) forget(id uint32) {
	c.mu.Lock()
	delete(c.pending, id)
	c.mu.Unlock()
}

func (c *Connection) write(ctx context.Context, data []byte) error {
	c.writeMu.Lock()
	defer c.writeMu.Unlock()
	if err := c.ws.Write(ctx, websocket.MessageBinary, data); err != nil {
		return fmt.Errorf("sdk: send to server: %w", err)
	}
	return nil
}
