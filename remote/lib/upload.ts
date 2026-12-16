// `POST /api/upload` (PROTOCOL.md, "Attachments"): what the relay checks before it reads the body, and the body read
// a chunk at a time. Transport-free, so it is unit tested without a server.
import { MAX_UPLOAD_BYTES, UPLOAD_EXT_RE } from './protocol';

export interface UploadRequest {
  producerId: string;
  sessionId: string;
  ext: string;
  /** The whole file's, from `Content-Length`. */
  size: number;
}

export type ParsedUpload = { ok: true; req: UploadRequest } | { ok: false; status: number; error: string };

/**
 * The query (`producer`, `session`, `ext`) and the body's length headers of an upload, checked before a byte of the
 * body is read: a missing or bad `Content-Length` (or a chunked body) is 400, one over the cap 413 `too_large`.
 */
export function parseUploadRequest(query: URLSearchParams, headers: { 'content-length'?: string; 'transfer-encoding'?: string }): ParsedUpload {
  const bad = (status: number, error: string): ParsedUpload => ({ ok: false, status, error });
  const [producerId, sessionId, ext] = [query.get('producer') ?? '', query.get('session') ?? '', query.get('ext') ?? ''];
  if (!producerId || !sessionId || producerId.length > 512 || sessionId.length > 512) return bad(400, 'producer and session are needed');
  if (!UPLOAD_EXT_RE.test(ext)) return bad(400, 'bad_ext');
  const len = headers['content-length'];
  if (headers['transfer-encoding'] !== undefined || len === undefined || !/^\d{1,15}$/.test(len)) return bad(400, 'content_length_required');
  const size = Number(len);
  if (size > MAX_UPLOAD_BYTES) return bad(413, 'too_large');
  return { ok: true, req: { producerId, sessionId, ext, size } };
}

/** A body read on demand: `next(max)` gives the next up to `max` bytes (fewer only at the end), null once it ended. */
export interface ChunkSource {
  next(max: number): Promise<Buffer | null>;
}

/**
 * A `ChunkSource` over a stream (an HTTP request): it pulls pieces only while `next` is filling a chunk, so the
 * stream stays paused (TCP backpressure) while a chunk waits for the window's answer. It holds at most one chunk
 * plus the rest of the last piece read.
 */
export function chunkSource(body: AsyncIterable<Uint8Array>): ChunkSource {
  const it = body[Symbol.asyncIterator]();
  let carry: Buffer = Buffer.alloc(0);
  let ended = false;
  return {
    async next(max) {
      const parts: Buffer[] = carry.length ? [carry] : [];
      let have = carry.length;
      carry = Buffer.alloc(0);
      while (have < max && !ended) {
        const r = await it.next();
        if (r.done) {
          ended = true;
          break;
        }
        const b = Buffer.from(r.value.buffer, r.value.byteOffset, r.value.byteLength);
        parts.push(b);
        have += b.length;
      }
      if (have === 0) return null;
      const all = parts.length === 1 ? parts[0] : Buffer.concat(parts, have);
      if (all.length > max) carry = all.subarray(max);
      return all.subarray(0, max);
    },
  };
}
