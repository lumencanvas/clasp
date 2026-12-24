# State & Lifecycle Diagrams

All diagrams use [Mermaid](https://mermaid.js.org/) syntax.

## Authentication Flow

```mermaid
flowchart TD
    A[User opens /] --> E0{User choice}
    E0 -->|Name + relay URL, Connect| H[POST /auth/guest]
    E0 -->|Sign up or sign in| D[Navigate to /auth]
    A2[User opens /chat without a token] --> D

    D --> E{User choice}
    E -->|Register| F[POST /auth/register]
    E -->|Login| G[POST /auth/login]

    F -->|Rate limit check| F1{IP blocked?}
    F1 -->|Yes| F2[429 Too Many Requests]
    F1 -->|No| F3{Username taken, in any case?}
    F3 -->|Yes| F4[409 Conflict]
    F3 -->|No| F5[Argon2 hash password]
    F5 --> F6[Insert into SQLite]
    F6 --> F7[Generate CPSK token with scopes]
    F7 --> I

    G -->|Rate limit check| G1{IP blocked?}
    G1 -->|Yes| G2[429 Too Many Requests]
    G1 -->|No| G1b[Wait if the username has 5+ recent failures]
    G1b --> G3[Lookup user in SQLite]
    G3 -->|Not found| G5
    G3 -->|Found| G5[Argon2 verify password]
    G5 -->|Wrong or no user| G6[401 + record failed attempt]
    G5 -->|Correct| G7[Clear username counter + generate token]
    G7 --> I

    H -->|Rate limit check| H1{IP blocked?}
    H1 -->|Yes| H2[429 Too Many Requests]
    H1 -->|No| H3{user_id + guest_secret provided?}
    H3 -->|Yes| H4{Valid format, a guest id, secret matches?}
    H4 -->|No| H5[400/409 Error, app asks again without the id]
    H4 -->|Yes| H6[Generate token with scopes]
    H3 -->|No| H7[New guest id + guest_secret]
    H7 --> H6
    H6 --> I

    I[Store token + userId in localStorage] --> J[useClasp.connect with token]
    J --> K[WebSocket HELLO + token]
    K --> L[Relay validates token]
    L --> M[WELCOME + SNAPSHOT]
    M --> C[Navigate to /chat]
    C --> N[App ready]
```

## Room Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Creating: User fills RoomCreateDialog

    Creating --> Active: createRoom()
    note right of Creating
        1. Generate roomId (UUID)
        2. Set room meta via CLASP
        3. Register in room/ns registry
        4. Auto-join locally
    end note

    Active --> Encrypted: enableEncryption(roomId)
    note right of Encrypted
        1. Session makes a new group key
        2. Key kept in the key store (IndexedDB)
        3. Publish signed announcement
    end note

    Active --> Active: Members join/leave
    Encrypted --> Encrypted: Members join/leave

    Encrypted --> KeyRotation: Creator or admin bans user
    note right of KeyRotation
        1. Forget the banned member's announcement
        2. Session makes a new group key
        3. Seal it for each remaining member
    end note
    KeyRotation --> Encrypted: New key active

    Active --> Deleted: Creator deletes room
    Encrypted --> Deleted: Creator deletes room
    note right of Deleted
        1. Set registry entries to null (public and namespace)
        2. Remove from local state
        3. Leave room
    end note

    Deleted --> [*]
```

## E2E Key Exchange Sequence

`@clasp-to/crypto` wire v2. Every announcement and key exchange message is signed by the sender's identity key and carries the room, the sender, the recipient and the time.

```mermaid
sequenceDiagram
    participant A as Alice (key holder)
    participant R as CLASP Relay
    participant B as Bob (new member)

    Note over A: Has room key + identity key
    Note over B: Joins encrypted room, no key

    B->>R: subscribe(/room/R1/_e2e/keyex/bob)
    B->>R: set(/room/R1/_e2e/pubkey/bob, signed announcement)

    R->>A: SET: /room/R1/_e2e/pubkey/bob

    A->>A: Check signature, time, password proof
    A->>A: Pin Bob's identity key (TOFU)
    A->>A: ECDH + HKDF, seal room key for Bob

    A->>R: emit(/room/R1/_e2e/keyex/bob, signed key exchange)

    R->>B: PUBLISH: /room/R1/_e2e/keyex/bob

    B->>B: Check signature, recipient, time, proof
    B->>B: Pin Alice's identity key, open room key
    B->>B: onGroupKey: stop waiting

    Note over B: Can now encrypt/decrypt messages
```

## Password-Gated Key Exchange

The room secret is PBKDF2(password, salt). Room meta has the salt and `passwordCheck` (a hash of the secret); the secret is never sent.

```mermaid
sequenceDiagram
    participant J as Joining User
    participant R as CLASP Relay
    participant H as Key Holder

    J->>J: secret = PBKDF2(password, meta.passwordSalt)
    J->>J: Check hash(secret) == meta.passwordCheck
    J->>R: set(/room/R1/_e2e/pubkey/joiner, announcement + HMAC(secret) proof)

    R->>H: SET: /room/R1/_e2e/pubkey/joiner

    alt proof checks with H's secret
        H->>R: emit(/room/R1/_e2e/keyex/joiner, sealed key + proof)
        R->>J: PUBLISH: sealed room key
        J->>J: Check proof, open room key
    else no proof or wrong secret
        Note over H: Skip key exchange
        Note over J: Remains without key
    end
```

## Presence & Typing State Machine

```mermaid
stateDiagram-v2
    state "Presence" as P {
        [*] --> Offline
        Offline --> Online: joinChat() -> announcePresence()
        Online --> Online: Heartbeat every 10s
        Online --> Stale: No heartbeat for 25s
        Stale --> Offline: pruneStale()
        Online --> Offline: leaveChat() -> set(null)
    }

    state "Typing" as T {
        [*] --> NotTyping
        NotTyping --> Typing: handleTyping()
        note right of Typing
            set(/room/{rid}/typing/{uid}, {name, timestamp})
        end note
        Typing --> NotTyping: stopTyping() after 2s idle
        note right of NotTyping
            set(/room/{rid}/typing/{uid}, null)
        end note
        Typing --> NotTyping: sendMessage()
    }
```

### Presence Timing Constants

| Constant | Value | Purpose |
|----------|-------|---------|
| `PRESENCE_HEARTBEAT` | 10,000 ms | Interval between presence announcements |
| `PRESENCE_STALE` | 25,000 ms | Time before a participant is considered stale |
| `TYPING_TIMEOUT` | 2,000 ms | Idle time before typing indicator clears |
| `TYPING_EXPIRE` | 3,000 ms | Remote typing indicator auto-expiry |
| `DISCONNECT_GRACE` | 5,000 ms | Grace period before a disconnected video peer connection is closed |

## Message Flow (Encrypted Room)

```mermaid
flowchart TD
    A[User types message] --> F{Waiting for key?}
    F -->|Yes| G[Show key-wait warning]
    F -->|No| B{Rate limit check}
    B -->|Blocked| C[Show throttle warning]
    B -->|OK| D{Starts with /?}
    D -->|Yes, a known command| E[Route to plugin system]
    D -->|No, or unknown command| H[Build and sign message payload]

    H --> I{Room encrypted?}
    I -->|No| J[Emit plaintext payload]
    I -->|Yes| K[Encrypt whole message into one envelope]
    K --> L{Have a key?}
    L -->|No| Y[Show no-key warning, send nothing]
    L -->|Yes| N[Emit envelope]

    J --> O[Add optimistic local message]
    N --> O
    O --> P[Persist to IndexedDB]

    J --> Q[CLASP emit to /room/rid/messages]
    N --> Q

    Q --> R[Relay fans out to subscribers]
    R --> S[Other clients receive]
    S --> T{E2E envelope?}
    T -->|No| U[Display plaintext]
    T -->|Yes| V[Decrypt, bound to address and sender]
    V --> W{Decrypt success?}
    W -->|Yes| U
    W -->|No| X[Show key-unavailable placeholder]
```

## WebSocket Connection State

```mermaid
stateDiagram-v2
    [*] --> Disconnected

    Disconnected --> Connecting: useClasp.connect()
    Connecting --> Connected: WELCOME received
    Connecting --> Disconnected: Connection error

    Connected --> Reconnecting: Connection lost (onDisconnect, auto-reconnect enabled)
    Reconnecting --> Connected: WELCOME again (onConnect)
    Reconnecting --> Disconnected: 10 attempts failed, or relay refused the token (ERROR 300 or 302)

    Connected --> Disconnected: useClasp.disconnect()
```

## Room Join Flow (with Crypto)

```mermaid
flowchart TD
    A[joinChat called] --> B[Load cached messages from IndexedDB]
    B --> C[Subscribe to /room/rid/messages]
    C --> C2[Watch /room/rid/kicks/uid]
    C2 --> D[Subscribe to /room/rid/presence/*]
    D --> E[Subscribe to /room/rid/typing/*]
    E --> F[Load room key from IndexedDB]

    F --> G[Subscribe to /room/rid/meta]
    G --> H{meta.encrypted?}
    H -->|No| I[Announce presence + heartbeat]
    H -->|Yes| J{Have room key?}

    J -->|Yes| K[Subscribe key exchange]
    J -->|No| L[Set waitingForKey = true]
    L --> M[Subscribe key exchange]
    M --> N[Request room key - publish signed announcement]
    N --> O[Start retry interval every 5s]

    K --> I
    O --> I

    I --> P[Room active]

    Q[Key exchange response received] --> R[Decrypt room key]
    R --> S[Store in-memory + IndexedDB]
    S --> T[waitingForKey = false]
```

## DM Lifecycle

```mermaid
sequenceDiagram
    participant A as User A (initiator)
    participant R as CLASP Relay
    participant B as User B (recipient)

    Note over A,B: Prerequisite: A and B are friends

    A->>A: createDM(B.id, B.name)
    Note over A: roomId = dm-{first 8 of each id, sorted}

    A->>R: set(/chat/room/{roomId}/meta, {type:DM, creatorId, dmUsers})
    A->>R: set(/chat/user/{B.id}/dms/{roomId}, {fromId, fromName, roomId, timestamp})

    R->>B: SET: /chat/user/{B.id}/dms/{roomId}

    Note over B: handleIncomingDM()
    B->>B: Add room to local state + joinedRoomIds
    B->>R: subscribe(/chat/room/{roomId}/meta)
    R->>B: SNAPSHOT: room metadata (dmUsers map)

    Note over A,B: Both can now exchange messages at /chat/room/{roomId}/messages
```

### DM Reconnect (Page Refresh)

```mermaid
flowchart TD
    A[Page loads] --> B[joinedRoomIds restored from localStorage]
    B --> C[rooms Map is empty]
    C --> D[CLASP connects + receives snapshot]
    D --> E[subscribeDMInbox replays cached /dms/* entries]
    E --> F{joinedRoomIds.has AND rooms.has?}
    F -->|Both true| G[Skip - already synced]
    F -->|rooms missing| H[handleIncomingDM populates rooms Map]
    H --> I[fetchRoomMeta for full dmUsers data]
    I --> J[DM visible in sidebar]
```

## Namespace Tree

```mermaid
graph TD
    R["/chat/registry/ns"] --> G["gaming"]
    R --> M["music"]
    R --> D["dev"]

    G --> G1["gaming/minecraft"]
    G --> G2["gaming/factorio"]
    G1 --> G1R1["room: survival-server"]
    G1 --> G1R2["room: creative-builds"]
    G2 --> G2R1["room: megabase"]

    M --> MR1["room: listening-party"]
    M --> MR2["room: production-tips"]

    D --> D1["dev/rust"]
    D --> D2["dev/web"]
    D1 --> D1R1["room: async-questions"]
    D2 --> D2R1["room: vue-help"]

    style R fill:#1a1a2e,stroke:#457b9d
    style G fill:#1a1a2e,stroke:#2a9d8f
    style M fill:#1a1a2e,stroke:#9b5de5
    style D fill:#1a1a2e,stroke:#f77f00
```

Namespace metadata is stored at `/chat/registry/ns-meta/{path}`:
```json
{
  "description": "All things Minecraft",
  "isPublic": true,
  "createdBy": "u-1234-abc",
  "createdAt": 1708123456789
}
```

A password-protected namespace adds two fields to the same meta (see `lib/roomPassword.js`):
```json
{
  "passwordSalt": "<random salt>",
  "passwordCheck": "<SHA-256 of PBKDF2(password, salt)>"
}
```

The namespace password is a client-side gate: it decides whether the app lists the namespace's rooms, and the relay does not enforce it. Namespaces from before 5.0 kept a hash at `.../__auth`, which the relay hides from every client, so they open without a password until their creator sets one again.
