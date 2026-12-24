// A read-only LevelDB reader, just enough to read the localStorage Chromium
// keeps under <userData>/Local Storage/leveldb (see storage-move.js). It reads
// every log and table file in the directory and keeps, for each key, the
// entry with the highest sequence number; a deletion removes the key.
//
// Formats (LevelDB doc/log_format.md and doc/table_format.md):
// - Log: 32 KiB blocks of records [crc u32][length u16][type u8][data];
//   a record split across blocks comes as FIRST, MIDDLE..., LAST. Each
//   whole record is a write batch [sequence u64][count u32] then entries
//   [tag u8][key varint-prefixed][value varint-prefixed, if tag is 1].
// - Table: a footer of two block handles (metaindex, index) and a magic
//   number; the index block's values are the handles of the data blocks.
//   A block is prefix-compressed entries, then restart offsets, then a
//   trailer [compression u8][crc u32]; compression 1 is Snappy. A table
//   key is the user key followed by [sequence << 8 | type] as u64.
//
// Checksums are not verified: a damaged record is skipped or ends the
// file's reading, and the caller treats what it finds as best effort.

const fs = require('fs');
const path = require('path');

const BLOCK_SIZE = 32768;
const HEADER_SIZE = 7;
const TABLE_MAGIC = Buffer.from([0x57, 0xfb, 0x80, 0x8b, 0x24, 0x75, 0x47, 0xdb]);
const FOOTER_SIZE = 48;

class Reader {
  constructor(buf, pos = 0) {
    this.buf = buf;
    this.pos = pos;
  }

  varint() {
    let result = 0;
    let mult = 1;
    for (let i = 0; i < 10; i++) {
      if (this.pos >= this.buf.length) throw new Error('truncated varint');
      const byte = this.buf[this.pos++];
      result += (byte & 0x7f) * mult;
      if (byte < 0x80) return result;
      mult *= 128;
    }
    throw new Error('varint too long');
  }

  bytes(n) {
    if (n < 0 || this.pos + n > this.buf.length) throw new Error('truncated bytes');
    const out = this.buf.subarray(this.pos, this.pos + n);
    this.pos += n;
    return out;
  }
}

/** Decompress a Snappy block (the raw format, not the framing format). */
function snappyDecompress(input) {
  const r = new Reader(input);
  const length = r.varint();
  const out = Buffer.alloc(length);
  let o = 0;
  while (r.pos < input.length) {
    const tag = input[r.pos++];
    const kind = tag & 3;
    if (kind === 0) {
      let len = tag >> 2;
      if (len >= 60) {
        const extra = len - 59;
        len = input.readUIntLE(r.pos, extra);
        r.pos += extra;
      }
      len += 1;
      if (r.pos + len > input.length || o + len > length) throw new Error('bad snappy literal');
      input.copy(out, o, r.pos, r.pos + len);
      r.pos += len;
      o += len;
      continue;
    }
    let len;
    let offset;
    if (kind === 1) {
      len = 4 + ((tag >> 2) & 7);
      offset = ((tag >> 5) << 8) | input[r.pos++];
    } else if (kind === 2) {
      len = 1 + (tag >> 2);
      offset = input.readUInt16LE(r.pos);
      r.pos += 2;
    } else {
      len = 1 + (tag >> 2);
      offset = input.readUInt32LE(r.pos);
      r.pos += 4;
    }
    if (offset === 0 || offset > o || o + len > length) throw new Error('bad snappy copy');
    for (let i = 0; i < len; i++, o++) out[o] = out[o - offset];
  }
  if (o !== length) throw new Error('snappy length mismatch');
  return out;
}

/** The whole records of a log file, joined across blocks. */
function logRecords(buf) {
  const records = [];
  let pending = null;
  let pos = 0;
  while (pos < buf.length) {
    const left = BLOCK_SIZE - (pos % BLOCK_SIZE);
    if (left < HEADER_SIZE) {
      pos += left;
      continue;
    }
    if (pos + HEADER_SIZE > buf.length) break;
    const length = buf.readUInt16LE(pos + 4);
    const type = buf[pos + 6];
    const start = pos + HEADER_SIZE;
    if (start + length > buf.length) break;
    const data = buf.subarray(start, start + length);
    pos = start + length;
    if (type === 0) {
      // Preallocated space: the rest of the block is empty.
      pos += BLOCK_SIZE - (pos % BLOCK_SIZE || BLOCK_SIZE);
      pending = null;
    } else if (type === 1) {
      records.push(data);
      pending = null;
    } else if (type === 2) {
      pending = [data];
    } else if (type === 3) {
      if (pending) pending.push(data);
    } else if (type === 4) {
      if (pending) records.push(Buffer.concat([...pending, data]));
      pending = null;
    } else {
      break;
    }
  }
  return records;
}

/** Feed the entries of one write batch to `put(key, sequence, value | null)`. */
function readBatch(record, put) {
  if (record.length < 12) return;
  const sequence = Number(record.readBigUInt64LE(0));
  const count = record.readUInt32LE(8);
  const r = new Reader(record, 12);
  for (let i = 0; i < count; i++) {
    const tag = r.bytes(1)[0];
    const key = r.bytes(r.varint());
    if (tag === 1) put(key, sequence + i, r.bytes(r.varint()));
    else if (tag === 0) put(key, sequence + i, null);
    else return;
  }
}

function readBlock(buf, handle) {
  const { offset, size } = handle;
  if (offset + size + 5 > buf.length) throw new Error('block outside the table');
  const raw = buf.subarray(offset, offset + size);
  const compression = buf[offset + size];
  if (compression === 0) return raw;
  if (compression === 1) return snappyDecompress(raw);
  throw new Error(`unsupported table compression ${compression}`);
}

/** The [key, value] entries of a table block. */
function blockEntries(block) {
  const restarts = block.readUInt32LE(block.length - 4);
  const end = block.length - 4 - 4 * restarts;
  const r = new Reader(block.subarray(0, end));
  const entries = [];
  let key = Buffer.alloc(0);
  while (r.pos < end) {
    const shared = r.varint();
    const unshared = r.varint();
    const valueLength = r.varint();
    key = Buffer.concat([key.subarray(0, shared), r.bytes(unshared)]);
    entries.push([key, r.bytes(valueLength)]);
  }
  return entries;
}

function blockHandle(r) {
  return { offset: r.varint(), size: r.varint() };
}

/** Feed the entries of a table file to `put(key, sequence, value | null)`. */
function readTable(buf, put) {
  if (buf.length < FOOTER_SIZE) return;
  const footer = buf.subarray(buf.length - FOOTER_SIZE);
  if (!footer.subarray(40).equals(TABLE_MAGIC)) return;
  const fr = new Reader(footer);
  blockHandle(fr); // metaindex
  const index = blockHandle(fr);
  for (const [, handleBytes] of blockEntries(readBlock(buf, index))) {
    const data = readBlock(buf, blockHandle(new Reader(handleBytes)));
    for (const [internalKey, value] of blockEntries(data)) {
      if (internalKey.length < 8) continue;
      const trailer = internalKey.readBigUInt64LE(internalKey.length - 8);
      const sequence = Number(trailer >> 8n);
      const type = Number(trailer & 0xffn);
      const key = internalKey.subarray(0, internalKey.length - 8);
      if (type === 1) put(key, sequence, value);
      else if (type === 0) put(key, sequence, null);
    }
  }
}

/**
 * Every live key and value in the LevelDB at `dir`, as a Map from the key
 * (a latin1 string of its bytes) to its value Buffer. Missing dir: empty.
 */
function readLevelDb(dir) {
  const latest = new Map();
  const put = (key, sequence, value) => {
    const k = key.toString('latin1');
    const seen = latest.get(k);
    if (!seen || sequence >= seen.sequence) latest.set(k, { sequence, value });
  };
  let names;
  try {
    names = fs.readdirSync(dir);
  } catch {
    return new Map();
  }
  for (const name of names) {
    const file = path.join(dir, name);
    try {
      if (name.endsWith('.log')) {
        for (const record of logRecords(fs.readFileSync(file))) readBatch(record, put);
      } else if (name.endsWith('.ldb') || name.endsWith('.sst')) {
        readTable(fs.readFileSync(file), put);
      }
    } catch {
      // A damaged or half-written file: use what the others hold.
    }
  }
  const live = new Map();
  for (const [key, { value }] of latest) {
    if (value) live.set(key, value);
  }
  return live;
}

/**
 * Decode a key or value of Chromium's localStorage: a format byte (0 for
 * UTF-16LE, 1 for Latin-1) followed by the string's bytes.
 */
function decodeStorageString(bytes) {
  if (bytes.length === 0) return null;
  if (bytes[0] === 1) return bytes.subarray(1).toString('latin1');
  if (bytes[0] === 0) return bytes.subarray(1).toString('utf16le');
  return null;
}

/**
 * The localStorage of `origin` (for example `file://`) in the LevelDB at
 * `dir`, as a plain object of strings.
 */
function readLocalStorage(dir, origin) {
  const prefix = `_${origin}\u0000`;
  const out = {};
  for (const [key, value] of readLevelDb(dir)) {
    if (!key.startsWith(prefix)) continue;
    const name = decodeStorageString(Buffer.from(key.slice(prefix.length), 'latin1'));
    const text = decodeStorageString(value);
    if (name !== null && text !== null) out[name] = text;
  }
  return out;
}

module.exports = { readLevelDb, readLocalStorage, snappyDecompress, logRecords };
