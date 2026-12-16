// GET: one address's current value, asked of the router.
//
// The reply is a one-entry SNAPSHOT, the message the router also sends
// after WELCOME and after each SUBSCRIBE, and those can hold a value older
// than one this client has written since. A router whose WELCOME lists
// `getid` (5.0 and later) echoes the id each GET carries, so a GET ends
// only with its own reply. An older router gets GETs without an id, and a
// GET ends with the next snapshot entry for its address, as in 4.5.

import type { ErrorMessage, GetMessage, SnapshotMessage, Value } from './types';

/** The WELCOME feature by which a router says it echoes GET ids. */
const GET_ID_FEATURE = 'getid';
/** ERROR code for an address with no value. */
export const ADDRESS_NOT_FOUND = 201;

/** How a waiting GET ends: a value, undefined for none, or the router's refusal. */
interface Waiting {
  address: string;
  resolve(value: Value | undefined): void;
  reject(error: Error): void;
}

/** The GETs waiting for their reply, by id. */
export class PendingGets {
  private waiting = new Map<number, Waiting>();
  /** Whether the router echoes GET ids: its WELCOME listed `getid`. */
  private correlated = false;

  /** Take note of a connection's WELCOME; a reconnect may reach another router version. */
  welcome(features: readonly string[]): void {
    this.correlated = features.includes(GET_ID_FEATURE);
  }

  open(id: number, waiting: Waiting): void {
    this.waiting.set(id, waiting);
  }

  close(id: number): void {
    this.waiting.delete(id);
  }

  /** The GET to send for waiting GET `id`: with the id only to a router that echoes it. */
  request(id: number, address: string): GetMessage {
    return this.correlated ? { type: 'GET', address, correlationId: id } : { type: 'GET', address };
  }

  /** The GETs still waiting, to ask again on a new connection. */
  requests(): GetMessage[] {
    return [...this.waiting].map(([id, w]) => this.request(id, w.address));
  }

  /** End the GETs `snapshot` answers. */
  snapshot(snapshot: SnapshotMessage): void {
    if (snapshot.correlationId !== undefined) {
      const waiting = this.take(snapshot.correlationId);
      const param = waiting && snapshot.params.find((p) => p.address === waiting.address);
      waiting?.resolve(param?.value);
    } else if (!this.correlated) {
      for (const param of snapshot.params) {
        for (const waiting of this.takeAll(param.address)) waiting.resolve(param.value);
      }
    }
  }

  /**
   * End the GET `error` answers: ERROR 201 (no value) or a refusal carrying
   * the GET's id. A router that does not echo ids sends ERROR 201 with the
   * GET's address only.
   */
  error(error: ErrorMessage): void {
    const end = (waiting: Waiting) => {
      if (error.code === ADDRESS_NOT_FOUND) waiting.resolve(undefined);
      else waiting.reject(new Error(`GET ${waiting.address} refused (${error.code}): ${error.message}`));
    };
    if (this.correlated) {
      const waiting = error.correlationId === undefined ? undefined : this.take(error.correlationId);
      if (waiting) end(waiting);
    } else if (error.code === ADDRESS_NOT_FOUND && error.address !== undefined) {
      for (const waiting of this.takeAll(error.address)) end(waiting);
    }
  }

  private take(id: number): Waiting | undefined {
    const waiting = this.waiting.get(id);
    this.waiting.delete(id);
    return waiting;
  }

  private takeAll(address: string): Waiting[] {
    const ended: Waiting[] = [];
    for (const [id, waiting] of this.waiting) {
      if (waiting.address !== address) continue;
      this.waiting.delete(id);
      ended.push(waiting);
    }
    return ended;
  }
}
