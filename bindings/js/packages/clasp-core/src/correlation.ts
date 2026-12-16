// The correlation id that may end a GET or SNAPSHOT: [flags:u8], then, if
// bit 0 is set, [id:u32]. It is written only when there is an id, so a
// message without one is encoded as 4.5 encodes it, and a 4.5 decoder
// ignores the bytes after the ones it reads.

/** Write the id, if there is one, at `offset`; returns the new offset. */
export function encodeCorrelation(view: DataView, offset: number, id: number | undefined): number {
  if (id === undefined) return offset;
  view.setUint8(offset++, 0x01);
  view.setUint32(offset, id, false);
  return offset + 4;
}

/** `message`, with the id that follows it at `offset` if there is one. */
export function withCorrelation<T extends object>(
  message: T,
  view: DataView,
  offset: number,
): T & { correlationId?: number } {
  if (offset >= view.byteLength) return message;
  const flags = view.getUint8(offset);
  if (!(flags & 0x01)) return message;
  return { ...message, correlationId: view.getUint32(offset + 1, false) };
}
