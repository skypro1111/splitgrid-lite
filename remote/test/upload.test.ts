import { describe, expect, it } from 'vitest';
import { MAX_UPLOAD_BYTES, parseProducerMsg, UPLOAD_CHUNK_BYTES, UPLOAD_ID_RE, type ProducerState, type Session } from '../lib/protocol';
import { Relay, type Conn, type UploadSink } from '../lib/relay';
import { chunkSource, parseUploadRequest, type ChunkSource } from '../lib/upload';

class FakeConn implements Conn {
  sent: unknown[] = [];
  send(data: string) {
    const m = JSON.parse(data) as { t?: string };
    // The relay's viewer count and sync requests are not what these tests look at.
    if (m.t !== 'viewers' && m.t !== 'sync') this.sent.push(m);
  }
  close() {}
  take<T = unknown>(): T[] {
    const out = this.sent as T[];
    this.sent = [];
    return out;
  }
}

type UploadCmd = { t: 'cmd'; id: string; sessionId: string; action: 'upload'; uploadId: string; ext: string; size: number; offset: number; data: string };

const hello = (over: Record<string, unknown> = {}) => ({
  t: 'hello',
  v: 2,
  producerId: 'dev1:env1',
  deviceId: 'dev1',
  deviceName: 'Test Mac',
  envId: 'env1',
  envName: 'Main',
  control: true,
  uploads: true,
  ...over,
});

const session = (id: string, over: Partial<Session> = {}): Session => ({
  id,
  paneId: 'pane1',
  workspaceId: 'ws1',
  agent: 'claude',
  state: 'working',
  startedAt: 1,
  updatedAt: 2,
  pending: null,
  ...over,
});

const flush = () => new Promise((r) => setTimeout(r, 0));

function ready(helloOver: Record<string, unknown> = {}, opts: ConstructorParameters<typeof Relay>[0] = {}) {
  let t = 1_000_000;
  let n = 0;
  const relay = new Relay({ now: () => t, newId: () => `r${++n}`, ...opts });
  const conn = new FakeConn();
  const link = relay.connectProducer('user_a', conn);
  const send = (m: unknown) => link.onMessage(JSON.stringify(m));
  send(hello(helloOver));
  send({ t: 'session', session: session('s1') });
  send({ t: 'session', session: session('s1/sub', { parentId: 's1', taskId: 't1' }) });
  conn.take();
  return { relay, conn, link, send, advance: (ms: number) => (t += ms) };
}

class Sink implements UploadSink {
  result: { path: string; size: number } | null = null;
  failed: [number, string] | null = null;
  calls = 0;
  done(path: string, size: number) {
    this.calls++;
    this.result = { path, size };
  }
  fail(status: number, error: string) {
    this.calls++;
    this.failed = [status, error];
  }
}

/** A body that counts how often it was read, so backpressure shows. */
class Body implements ChunkSource {
  reads = 0;
  private at = 0;
  constructor(readonly bytes: Buffer) {}
  async next(max: number) {
    this.reads++;
    if (this.at >= this.bytes.length) return null;
    const b = this.bytes.subarray(this.at, this.at + max);
    this.at += b.length;
    return b;
  }
}

const req = (size: number, over: Record<string, unknown> = {}) => ({ producerId: 'dev1:env1', sessionId: 's1', ext: 'png', size, ...over });
const ack = (id: string, received: number) => ({ t: 'cmdResult', id, ok: true, data: { received } });
const done = (id: string, size: number, path = '/Users/x/remote-uploads/s1/1-a.png') => ({ t: 'cmdResult', id, ok: true, data: { path, size } });

describe('upload request', () => {
  const parse = (q: string, headers: Record<string, string> = { 'content-length': '10' }) => parseUploadRequest(new URLSearchParams(q), headers);

  it('takes producer, session, a lower-case ext and the Content-Length', () => {
    expect(parse('producer=p&session=s&ext=png')).toEqual({ ok: true, req: { producerId: 'p', sessionId: 's', ext: 'png', size: 10 } });
    expect(parse('producer=p&session=s&ext=bin', { 'content-length': '0' })).toMatchObject({ ok: true, req: { size: 0 } });
    expect(parse('producer=p&session=s&ext=abcdefghij')).toMatchObject({ ok: true });
  });

  it('refuses a bad ext, a missing or bad length, and a file over the cap', () => {
    for (const ext of ['', 'PNG', '.png', 'abcdefghijk', 'p-g', 'tar.gz', 'é']) expect(parse(`producer=p&session=s&ext=${encodeURIComponent(ext)}`)).toEqual({ ok: false, status: 400, error: 'bad_ext' });
    expect(parse('session=s&ext=png')).toMatchObject({ ok: false, status: 400 });
    expect(parse('producer=p&ext=png')).toMatchObject({ ok: false, status: 400 });
    const bad: Record<string, string>[] = [{}, { 'content-length': '-1' }, { 'content-length': '1e3' }, { 'content-length': ' 5' }, { 'content-length': '5', 'transfer-encoding': 'chunked' }];
    for (const h of bad) {
      expect(parse('producer=p&session=s&ext=png', h)).toEqual({ ok: false, status: 400, error: 'content_length_required' });
    }
    expect(parse('producer=p&session=s&ext=png', { 'content-length': String(MAX_UPLOAD_BYTES) })).toMatchObject({ ok: true });
    expect(parse('producer=p&session=s&ext=png', { 'content-length': String(MAX_UPLOAD_BYTES + 1) })).toEqual({ ok: false, status: 413, error: 'too_large' });
  });
});

describe('chunk source', () => {
  async function* pieces(sizes: number[], pulled: { n: number }) {
    let v = 0;
    for (const s of sizes) {
      pulled.n++;
      yield Buffer.alloc(s, v++);
    }
  }

  it('cuts a stream into chunks of the size asked for, reading only as much as needed', async () => {
    const pulled = { n: 0 };
    const src = chunkSource(pieces([3, 3, 3, 1], pulled));
    expect([...(await src.next(4))!]).toEqual([0, 0, 0, 1]);
    expect(pulled.n).toBe(2);
    expect([...(await src.next(4))!]).toEqual([1, 1, 2, 2]);
    expect(pulled.n).toBe(3);
    expect([...(await src.next(4))!]).toEqual([2, 3]);
    expect(await src.next(4)).toBeNull();
  });

  it('passes an error of the stream on', async () => {
    async function* broken() {
      yield Buffer.from('ab');
      throw new Error('aborted');
    }
    const src = chunkSource(broken());
    await expect(src.next(10)).rejects.toThrow('aborted');
  });
});

describe('protocol', () => {
  it("keeps hello.uploads and the window's answers to upload chunks", () => {
    const h = parseProducerMsg(JSON.stringify(hello()));
    expect(h.ok && h.msg.t === 'hello' && h.msg.uploads).toBe(true);
    const odd = parseProducerMsg(JSON.stringify(hello({ uploads: 'yes' })));
    expect(odd.ok && odd.msg.t === 'hello' && odd.msg.uploads).toBeUndefined();
    const a = parseProducerMsg(JSON.stringify(ack('r1', 5)));
    expect(a.ok && a.msg.t === 'cmdResult' && a.msg.data).toEqual({ received: 5 });
    const d = parseProducerMsg(JSON.stringify(done('r1', 5, '/p/a.png')));
    expect(d.ok && d.msg.t === 'cmdResult' && d.msg.data).toEqual({ path: '/p/a.png', size: 5 });
  });

  it('tells viewers that a window takes uploads', () => {
    const { relay } = ready();
    const v = new FakeConn();
    relay.connectViewer('user_a', v);
    const snap = v.take<{ producers: ProducerState[] }>()[0];
    expect(snap.producers[0].uploads).toBe(true);
  });
});

describe('pushing an upload', () => {
  it('sends the body in order, a chunk only after the last was answered, and answers where the window put it', async () => {
    const { relay, conn, send } = ready();
    const bytes = Buffer.from(Array.from({ length: 2 * UPLOAD_CHUNK_BYTES + 100 }, (_, i) => i % 251));
    const body = new Body(bytes);
    const sink = new Sink();
    relay.pushUpload('user_a', req(bytes.length), body, sink);
    await flush();
    const [c1, ...more] = conn.take<UploadCmd>();
    expect(more).toEqual([]);
    expect(c1).toMatchObject({ t: 'cmd', id: 'r1', sessionId: 's1', action: 'upload', ext: 'png', size: bytes.length, offset: 0 });
    expect(c1.uploadId).toMatch(UPLOAD_ID_RE);
    expect(body.reads).toBe(1);
    // Nothing more is read or sent while the window hasn't answered.
    await flush();
    expect([body.reads, conn.take().length]).toEqual([1, 0]);

    send(ack('r1', UPLOAD_CHUNK_BYTES));
    await flush();
    const [c2] = conn.take<UploadCmd>();
    expect(c2).toMatchObject({ id: 'r2', uploadId: c1.uploadId, size: bytes.length, offset: UPLOAD_CHUNK_BYTES });
    send(ack('r2', 2 * UPLOAD_CHUNK_BYTES));
    await flush();
    const [c3] = conn.take<UploadCmd>();
    expect(c3).toMatchObject({ id: 'r3', offset: 2 * UPLOAD_CHUNK_BYTES });
    const got = Buffer.concat([c1, c2, c3].map((c) => Buffer.from(c.data, 'base64')));
    expect(got.equals(bytes)).toBe(true);
    expect([c1, c2, c3].map((c) => Buffer.from(c.data, 'base64').length)).toEqual([UPLOAD_CHUNK_BYTES, UPLOAD_CHUNK_BYTES, 100]);
    expect(sink.calls).toBe(0);

    send(done('r3', bytes.length));
    await flush();
    expect([sink.result, sink.calls]).toEqual([{ path: '/Users/x/remote-uploads/s1/1-a.png', size: bytes.length }, 1]);
    // The body's end is never waited for: the size says which chunk is the last.
    expect(body.reads).toBe(3);
    // The slot is free again.
    for (let i = 0; i < 3; i++) relay.pushUpload('user_a', req(1), new Body(Buffer.from('x')), new Sink());
  });

  it('sends a file of exactly one chunk, and an empty file as one empty chunk', async () => {
    const { relay, conn, send } = ready();
    const one = new Sink();
    relay.pushUpload('user_a', req(UPLOAD_CHUNK_BYTES), new Body(Buffer.alloc(UPLOAD_CHUNK_BYTES, 7)), one);
    await flush();
    expect(conn.take<UploadCmd>().map((c) => [c.offset, Buffer.from(c.data, 'base64').length])).toEqual([[0, UPLOAD_CHUNK_BYTES]]);
    send(done('r1', UPLOAD_CHUNK_BYTES));
    await flush();
    expect(one.result?.size).toBe(UPLOAD_CHUNK_BYTES);

    const empty = new Sink();
    const body = new Body(Buffer.alloc(0));
    relay.pushUpload('user_a', req(0, { ext: 'txt' }), body, empty);
    await flush();
    expect(conn.take<UploadCmd>()).toMatchObject([{ id: 'r2', ext: 'txt', size: 0, offset: 0, data: '' }]);
    expect(body.reads).toBe(0);
    send(done('r2', 0, '/p/e.txt'));
    await flush();
    expect(empty.result).toEqual({ path: '/p/e.txt', size: 0 });
  });

  it('refuses before sending: unknown window, no uploads, control off, offline, too many at once', async () => {
    const cases: [Record<string, unknown>, Record<string, unknown>, number, string][] = [
      [{}, { producerId: 'x:y' }, 503, 'offline'],
      [{ uploads: undefined }, {}, 409, 'uploads_unsupported'],
      [{ control: false }, {}, 403, 'control_off'],
    ];
    for (const [h, over, status, error] of cases) {
      const { relay, conn } = ready(h);
      const sink = new Sink();
      relay.pushUpload('user_a', req(3, over), new Body(Buffer.from('abc')), sink);
      expect(sink.failed).toEqual([status, error]);
      expect(conn.take()).toEqual([]);
    }
    // Another user's window is out of reach.
    const other = ready();
    const sink = new Sink();
    other.relay.pushUpload('user_b', req(3), new Body(Buffer.from('abc')), sink);
    expect(sink.failed).toEqual([503, 'offline']);

    // Whether the session is a main one of the window is its call; its refusals keep their statuses.
    for (const [error, status] of [['unknown_session', 404], ['control_off', 403], ['uploads_disabled', 409]] as const) {
      const w = ready();
      const s = new Sink();
      w.relay.pushUpload('user_a', req(3, { sessionId: 's1/sub' }), new Body(Buffer.from('abc')), s);
      await flush();
      const [ask] = w.conn.take<UploadCmd>();
      w.send({ t: 'cmdResult', id: ask.id, ok: false, error });
      await flush();
      expect(s.failed).toEqual([status, error]);
    }

    // The latest `control` frame counts, not the hello's.
    const ctl = ready();
    ctl.send({ t: 'control', control: false });
    const off = new Sink();
    ctl.relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), off);
    expect(off.failed).toEqual([403, 'control_off']);

    const gone = ready();
    gone.link.onClose();
    const offline = new Sink();
    gone.relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), offline);
    expect(offline.failed).toEqual([503, 'offline']);

    const busy = ready({}, { maxPulls: 0 });
    const sinks = [new Sink(), new Sink(), new Sink(), new Sink()];
    for (const s of sinks) busy.relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), s);
    expect(sinks.map((s) => s.failed?.[0] ?? null)).toEqual([null, null, null, 429]);
  });

  it("passes the window's refusal on as 502 with its code, and a bad answer as 502", async () => {
    const { relay, send } = ready();
    const refused = new Sink();
    relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), refused);
    await flush();
    send({ t: 'cmdResult', id: 'r1', ok: false, error: 'quota' });
    await flush();
    expect(refused.failed).toEqual([502, 'quota']);

    const wrongSize = new Sink();
    relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), wrongSize);
    await flush();
    send(done('r2', 4));
    await flush();
    expect(wrongSize.failed).toEqual([502, 'bad_answer']);

    const big = Buffer.alloc(UPLOAD_CHUNK_BYTES + 1);
    const wrongReceived = new Sink();
    relay.pushUpload('user_a', req(big.length), new Body(big), wrongReceived);
    await flush();
    send(ack('r3', 5));
    await flush();
    expect(wrongReceived.failed).toEqual([502, 'bad_answer']);
  });

  it('ignores answers from another window and late answers', async () => {
    const { relay, conn, send } = ready();
    const otherConn = new FakeConn();
    const other = relay.connectProducer('user_a', otherConn);
    other.onMessage(JSON.stringify(hello({ producerId: 'dev2:env1', deviceId: 'dev2' })));
    const sink = new Sink();
    relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), sink);
    await flush();
    other.onMessage(JSON.stringify(done('r1', 3, '/evil')));
    await flush();
    expect(sink.calls).toBe(0);
    send(done('r1', 3));
    await flush();
    send(done('r1', 3, '/again'));
    await flush();
    expect([sink.result?.path, sink.calls]).toEqual(['/Users/x/remote-uploads/s1/1-a.png', 1]);
    expect(conn.take().length).toBe(1);
  });

  it('stops on a short or broken body, when the viewer leaves, the window goes offline or does not answer', async () => {
    const short = ready();
    const s1 = new Sink();
    short.relay.pushUpload('user_a', req(10), new Body(Buffer.from('abc')), s1);
    await flush();
    expect(s1.failed).toEqual([400, 'short_body']);
    expect(short.conn.take()).toEqual([]);

    const broken = ready();
    const s2 = new Sink();
    broken.relay.pushUpload('user_a', req(10), { next: () => Promise.reject(new Error('aborted')) }, s2);
    await flush();
    expect(s2.failed).toEqual([400, 'body_failed']);

    // The viewer leaves while a chunk waits for its answer: nothing more is read or sent, nothing told.
    const left = ready();
    const big = Buffer.alloc(UPLOAD_CHUNK_BYTES * 2);
    const body = new Body(big);
    const s3 = new Sink();
    const cancel = left.relay.pushUpload('user_a', req(big.length), body, s3);
    await flush();
    expect(left.conn.take().length).toBe(1);
    cancel();
    left.send(ack('r1', UPLOAD_CHUNK_BYTES));
    await flush();
    expect([left.conn.take().length, body.reads, s3.calls]).toEqual([0, 1, 0]);
    // Its slot is free: three more fit.
    const after = [new Sink(), new Sink(), new Sink()];
    for (const s of after) left.relay.pushUpload('user_a', req(1), new Body(Buffer.from('x')), s);
    expect(after.map((s) => s.failed)).toEqual([null, null, null]);

    const offline = ready();
    const s4 = new Sink();
    offline.relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), s4);
    await flush();
    offline.link.onClose();
    await flush();
    expect(s4.failed).toEqual([503, 'offline']);

    const slow = ready();
    const s5 = new Sink();
    slow.relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), s5);
    await flush();
    slow.advance(29_000);
    slow.relay.sweep();
    expect(s5.calls).toBe(0);
    slow.advance(1_000);
    slow.relay.sweep();
    expect(s5.failed).toEqual([504, 'timeout']);
    slow.send(done('r1', 3));
    await flush();
    expect(s5.calls).toBe(1);
  });

  it('does not count a slow viewer against the window: the timeout runs only while a chunk waits', async () => {
    const { relay, send, advance } = ready();
    let release: ((b: Buffer) => void) | null = null;
    const first = Buffer.alloc(UPLOAD_CHUNK_BYTES);
    let reads = 0;
    const body: ChunkSource = {
      next: () => (reads++ === 0 ? Promise.resolve(first) : new Promise<Buffer>((r) => (release = r))),
    };
    const sink = new Sink();
    relay.pushUpload('user_a', req(UPLOAD_CHUNK_BYTES + 3), body, sink);
    await flush();
    send(ack('r1', UPLOAD_CHUNK_BYTES));
    await flush();
    advance(120_000);
    relay.sweep();
    expect(sink.calls).toBe(0);
    release!(Buffer.from('abc'));
    await flush();
    send(done('r2', UPLOAD_CHUNK_BYTES + 3));
    await flush();
    expect(sink.result?.size).toBe(UPLOAD_CHUNK_BYTES + 3);
  });

  it('keeps uploads apart from file pulls in the limit', async () => {
    const { relay } = ready({}, { maxUploads: 1 });
    const a = new Sink();
    const b = new Sink();
    relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), a);
    relay.pushUpload('user_a', req(3), new Body(Buffer.from('abc')), b);
    expect([a.failed, b.failed]).toEqual([null, [429, 'too_many_uploads']]);
  });
});
