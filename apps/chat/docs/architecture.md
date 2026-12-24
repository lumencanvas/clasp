# Architecture Overview

## System Topology

```
+------------------+          wss://           +------------------+
|   Vue 3 SPA      | <======================> |   CLASP Relay    |
|   (Browser)      |     CLASP Protocol       |   (Rust)         |
|                  |     Binary WebSocket      |                  |
|  - Chat UI       |                           |  - State store   |
|  - E2E crypto    |                           |  - Pub/sub       |
|  - IndexedDB     |          https://         |  - Scope enforce |
|  - Web Crypto    | -----------------------> |  - Auth API      |
|                  |     REST (register/       |  - SQLite users  |
+------------------+     login/guest/logout)   +------------------+
                                                       |
                                                 State snapshot
                                                       |
                                                 /data/state.json
```

The system has two main components:

1. **Frontend** (`apps/chat/`): A Vue 3 single-page application that handles all UI, E2E encryption, and state management via composables.

2. **Relay Server** (`deploy/relay/`): A Rust binary that runs two services:
   - **WebSocket server** (default port 7330): The CLASP protocol endpoint that handles real-time state synchronization and pub/sub messaging.
   - **HTTP auth server** (`--auth-port`, 7350 in every chat deployment): REST endpoints for user registration, login, guest access and logout. Issues CPSK tokens with scoped permissions.

All real-time communication flows through the CLASP protocol over a single WebSocket connection per client. The relay has no chat code: it stores and forwards state by address, and enforces the token's scopes and the write and visibility rules of its app config (`deploy/relay/config/chat.json`).

## Frontend Architecture

### Pages

The app has three route pages:

| Route | Page | Purpose |
|-------|------|---------|
| `/` | `JoinPage.vue` | Landing page: display name, relay URL, guest access, join-link handling |
| `/auth` | `AuthPage.vue` | Registration and login forms |
| `/chat` | `ChatPage.vue` | Main chat interface (requires auth token) |

Navigation guard in `router.js` redirects unauthenticated users from `/chat` to `/auth`, forwarding any `?join=` query parameter.

### Component Tree

```
ChatPage.vue
├── AppLayout.vue
│   ├── AppSidebar.vue
│   │   ├── RoomList.vue
│   │   │   └── RoomListItem.vue (per room)
│   │   ├── FriendList.vue
│   │   │   └── FriendItem.vue (per friend)
│   │   ├── RoomDiscovery.vue
│   │   │   ├── NamespaceCard.vue (per namespace)
│   │   │   └── NamespaceCreateDialog.vue
│   │   ├── NamespaceGroup.vue (per pinned namespace)
│   │   ├── RoomCreateDialog.vue
│   │   └── StatusPicker.vue
│   │
│   ├── AppHeader.vue
│   │   └── UserProfilePopup.vue
│   │
│   └── [Main Content Area]
│       ├── ChatView.vue (text rooms)
│       │   ├── MessageList.vue / VirtualMessageList.vue
│       │   │   ├── MessageItem.vue (per message)
│       │   │   │   ├── ReactionBadge.vue
│       │   │   │   └── ReactionPicker.vue
│       │   │   └── SystemMessage.vue
│       │   ├── MessageComposer.vue
│       │   │   └── EmojiPicker.vue
│       │   ├── MemberList.vue
│       │   │   └── MemberItem.vue
│       │   │       └── UserAvatar.vue
│       │   ├── TypingIndicator.vue
│       │   ├── KeyChangeWarning.vue
│       │   └── AdminPanel.vue
│       │
│       ├── VideoChannelView.vue (video rooms)
│       │   ├── VideoGrid.vue
│       │   │   └── VideoTile.vue (per participant)
│       │   ├── VideoControls.vue
│       │   ├── LocalPreview.vue
│       │   └── AdminPanel.vue
│       │
│       └── ComboChannelView.vue (combo rooms)
│           ├── [Video section]
│           │   ├── LocalPreview.vue
│           │   ├── VideoGrid.vue
│           │   │   └── VideoTile.vue (per participant)
│           │   └── VideoControls.vue
│           ├── [Chat section: inlined, not ChatView]
│           │   ├── MessageList.vue
│           │   ├── MessageComposer.vue
│           │   └── TypingIndicator.vue
│           └── AdminPanel.vue
```

### Composable Layer

All state management uses Vue 3 composables (the Composition API). Most composables keep module-level state, so calling `useFoo()` from any component returns the same shared reactive state; `useChat(roomId)` and `useAdmin(roomId)` make state per room.

| Composable | Responsibility |
|------------|----------------|
| `useClasp` | WebSocket connection lifecycle, CLASP `set`/`emit`/`subscribe`/`get`/`stream`/`bundle` wrappers |
| `useIdentity` | User identity (userId, displayName, avatarColor, status), profile announcement |
| `useAuth` | HTTP auth API calls (register, login), token/credential storage, logout (calls `/auth/logout` to revoke the token, then clears local storage) |
| `useRooms` | Room CRUD, join/leave, room registry discovery, DM creation |
| `useChat` | Per-room messaging: send/receive/edit/delete, presence, typing, message signing and verification |
| `useCrypto` | Room E2E on `@clasp-to/crypto` wire v2: one `E2ESession` per open room, signed key exchange, key rotation, password-gated key exchange |
| `useSigning` | ECDSA P-256 message signing: non-extractable keypair generation, sign/verify, peer key cache |
| `useKeyVerification` | TOFU key verification: members' E2E identity key fingerprints, key change warnings, per-room warning state |
| `useAdmin` | Room administration: kick/ban/unban, promote/demote admins, room meta updates, moderator message delete |
| `useNamespaces` | Namespace tree management: create/browse/subscribe, password protection, nested hierarchy |
| `useFriends` | Friend requests: send/accept/reject, two-step handshake via CLASP state |
| `useVideoRoom` | WebRTC video calls: SFU-less mesh via CLASP signaling, track management, per-peer audio level detection |
| `useVideoLayout` | Video layout modes (grid/spotlight/sidebar), peer pinning, active speaker auto-spotlight |
| `useAudioLevel` | Audio level detection via Web Audio API AnalyserNode; returns reactive `isSpeaking` and `audioLevel` |
| `useReactions` | Message reactions: add/remove, per-message reaction aggregation |
| `useNotifications` | Browser notifications, per-room unread counts |
| `useStorage` | IndexedDB persistence for messages and room secrets |

### Dependency Graph

```
useChat ──────> useClasp
    │           useIdentity
    │           useCrypto ──────> useClasp, useIdentity, useKeyVerification
    │           useSigning ────> useClasp, useIdentity
    │           useNotifications
    │           useStorage
    │           useRooms
    │
useAdmin ─────> useClasp, useIdentity, useRooms, useCrypto
useNamespaces > useClasp, useIdentity
useFriends ──> useClasp, useIdentity, useNotifications
useRooms ────> useClasp, useIdentity, useFriends, useNamespaces
useVideoRoom > useClasp, useIdentity, useAudioLevel
useVideoLayout > (receives isScreenSharing + speakingPeerIds from useVideoRoom)
useAudioLevel  > (standalone, used internally by useVideoRoom)
useKeyVerification > (standalone, reads pins from the key store via keyStore.js)
useAuth ──────> (standalone HTTP, no CLASP dependency)
```

### Utility Modules

| Module | Location | Purpose |
|--------|----------|---------|
| `crypto.js` | `src/lib/` | Web Crypto API wrappers: ECDSA P-256 message signing, PBKDF2 |
| `roomPassword.js` | `src/lib/` | Room secret, `passwordCheck` and password verification |
| `keyStore.js` | `src/lib/` | The `@clasp-to/crypto` key store (IndexedDB `clasp-crypto-chat`) |
| `storage.js` | `src/lib/` | IndexedDB operations: message cache, room secrets, signing public keys |
| `constants.js` | `src/lib/` | CLASP address prefixes, TTL values, room types, avatar colors |
| `plugins.js` | `src/lib/` | Slash command system for chat (extensible plugin architecture) |
| `markdown.js` | `src/lib/` | Lightweight markdown renderer (bold, italic, code, links, strikethrough) with XSS protection |
| `utils.js` | `src/lib/` | Helper functions: `generateId`, `formatTime`, `formatRelativeTime`, `getInitials`, `getAvatarColor`, `truncate` |
| `emoji-data.js` | `src/lib/` | Emoji dataset for the emoji picker component |

## Relay Server Architecture

### Binary Structure

The relay is a single Rust binary (`clasp-relay`). The flags a chat deployment uses:

```
clasp-relay
  --ws-port <PORT>         WebSocket port (default: 7330)
  --auth-port <PORT>       Auth HTTP port; turns authentication on (off by default)
  --auth-db <PATH>         SQLite accounts database (default: relay-auth.db)
  --persist <PATH>         State snapshot file (off by default)
  --app-config <PATH>      Scopes and rules (config/chat.json)
  --cors-origin <ORIGINS>  Comma-separated allowed CORS origins
```

The rest are in `clasp-relay --help` and the [relay CLI reference](../../../docs/reference/relay-cli.md).

### Internal Components

```
main.rs                CLI arg parsing (clap), logging, then server.rs
config/                Flags (cli.rs); 4.5 command lines read with a warning (legacy.rs)
server.rs, server/
├── router_setup.rs    CLASP Router (clasp-router crate)
│   ├── State store (params by address, bounded by --max-params and --max-state-bytes)
│   ├── Subscription matching (`*` and `**` patterns)
│   ├── Scope enforcement on every frame in and out (CPSK tokens)
│   ├── HELLO/WELCOME handshake and token validation
│   ├── Token recheck every 15 s (--token-recheck); a session closes when its token expires
│   ├── Rate limiting (token bucket per session, --rate-limit)
│   └── Binary frame codec (clasp-core crate)
├── protocols.rs       Listeners: WebSocket (tokio-tungstenite), and QUIC, MQTT, OSC when enabled
├── app_rules.rs       App config write rules and snapshot visibility (chat.json)
├── auth_servers.rs    Auth HTTP server, and the admin API with --admin-port
└── persist.rs         State persistence
    ├── Periodic snapshot (--persist-interval, default 30 s) and one at shutdown
    └── Atomic write (tmp + rename)

auth.rs, auth/
├── Auth HTTP server (axum)
│   ├── POST /auth/register
│   ├── POST /auth/login
│   ├── POST /auth/guest
│   └── POST /auth/logout (revokes the caller's token)
├── SQLite database
│   ├── users(id, username, password_hash, created_at)
│   └── guests(id, secret_hash, last_seen)
├── Argon2 password hashing (off the async runtime)
├── CPSK token generation with scoped permissions (from the app config's scope templates)
├── Rate limiting (per IP; failed logins per username add a delay)
└── Configurable CORS
```

### State Persistence

The relay keeps all CLASP params in memory. With `--persist`, they are serialized to disk:

1. Every `--persist-interval` seconds (default 30) and at shutdown, the full state snapshot is written to the `--persist` file (`/data/state.json` in the Docker Compose and droplet setups; the App Platform spec has none)
2. Writes are atomic: data goes to a `.tmp` file first, then `rename()` replaces the live file
3. On startup, the relay loads the snapshot to restore state

Events (`emit()`) are not persisted: they are fire-and-forget. Only `set()` params are included in the snapshot.

## Data Flow

### Message Send (Encrypted Room)

```
User types message
        │
        v
  useChat.sendMessage()
        │
        ├── Client-side rate limit check (5 msg/sec)
        ├── Slash command routing (if starts with /)
        │
        v
  useCrypto.encrypt(roomId, address, message)   [encrypted rooms]
        │
        ├── The room's E2ESession encrypts the whole message as JSON
        └── Envelope { _e2e: 1, v: 2, from, ct, iv }, bound to address and sender
        │
        v
  useClasp.emit(address, envelope or plain message)
        │
        └── CLASP PUBLISH message -> binary frame -> WebSocket
        │
        v
  CLASP Relay
        │
        ├── Scope check: write:/chat/room/*/messages (allowed)
        ├── Rate limit: token bucket per session (--rate-limit)
        └── Fan out to all subscribers of /chat/room/{roomId}/messages
        │
        v
  Other clients receive PUBLISH
        │
        v
  useChat.handleIncomingMessage()
        │
        ├── Detect an E2E envelope
        ├── useCrypto.decrypt(roomId, address, envelope) -> message
        └── Display in MessageList (placeholder if it cannot be opened)
```

### Room Creation

```
User fills RoomCreateDialog
        │
        v
  useRooms.createRoom({ name, type, isPublic, encrypted, ... })
        │
        ├── Generate roomId (crypto.randomUUID)
        ├── set(/chat/registry/rooms/{roomId}, roomData)    [if public]
        ├── set(/chat/registry/ns/{ns}/{roomId}, roomData)  [if in namespace]
        ├── set(/chat/room/{roomId}/meta, { name, type, encrypted, creatorId, ... })
        ├── Add to local rooms Map
        └── Auto-join (add to joinedRoomIds, persist to localStorage)
        │
        v
  If encrypted:
        │
        v
  useCrypto.enableEncryption(roomId)
        │
        ├── The room's E2ESession makes a new group key (kept in the key store)
        └── Publishes a signed announcement on /chat/room/{roomId}/_e2e/pubkey/{userId}
```

## Client-Side Storage

| Store | Technology | Contents |
|-------|-----------|----------|
| localStorage | Web Storage | Auth token, userId, guest secret, display name, avatar color, status, joined rooms, pinned namespaces, relay URL |
| IndexedDB `clasp-chat` | IndexedDB | `messages` store (roomId-indexed message cache), `crypto-keys` store (room secrets of password rooms), `signing-keys` store (the user's signing public key) |
| IndexedDB `clasp-crypto-chat` | IndexedDB | E2E identity key, group keys, TOFU pins (`@clasp-to/crypto`) |
| In-memory | JavaScript | Open `E2ESession`s, encrypted and keyed room sets, participant lists, typing indicators |

## Room Types

| Type | Constant | Description |
|------|----------|-------------|
| Text | `text` | Text-only chat room with message history |
| Video | `video` | WebRTC video/audio room with mesh topology |
| Combo | `combo` | Combined text chat + video grid |
| DM | `dm` | Direct message (two users, deterministic room ID, no registry listing) |

### Video Features

Video rooms (`video` and `combo` types) support multiple layout modes, active speaker detection, and peer pinning.

#### Layout Modes

| Mode | Description |
|------|-------------|
| Grid | Auto-fit responsive grid. All peers shown at equal size, tiles reflow based on container dimensions. |
| Spotlight | Large main tile + horizontal strip of thumbnails. The main tile shows the pinned or active speaker. |
| Sidebar | Large main tile + vertical strip of thumbnails. Same priority as spotlight, vertical layout. |

The layout is controlled by `useVideoLayout`, which exposes `setLayout(mode)`. Screen sharing automatically switches to spotlight and restores the previous layout when sharing stops.

#### Active Speaker Detection

`useAudioLevel` uses the Web Audio API `AnalyserNode` to detect speech:

- Samples audio at ~15fps (`fftSize: 256`, `getByteFrequencyData`)
- Speaking threshold: average frequency bin value > 15
- Debounce: 300ms timeout before marking a peer as no longer speaking
- `useVideoRoom` creates an `useAudioLevel` instance for each peer's audio track (local and remote)
- Speaking peer IDs are collected in a reactive `speakingPeerIds` Set (`'__local__'` for local user)

#### Peer Pinning

- Click or double-tap a video tile to pin that peer as the spotlight focus
- Pinned peer overrides automatic active speaker selection
- Click again to unpin and return to auto-speaker mode

#### Swipe Navigation

In spotlight mode on mobile, horizontal swipe on the main tile cycles through peers.

#### Resizable Combo Split

Combo rooms (`ComboChannelView`) render video and chat in a split layout with a draggable resize handle. The split is clamped between 20% and 80% of the container.

### DM Flow

DMs require an existing friendship. The "Message" button only appears on friend profiles.

```
User A clicks "Message" on friend B's profile
        │
        v
  useRooms.createDM(targetUserId, targetName)
        │
        ├── Generate deterministic roomId: dm-{first8(A)}-{first8(B)}
        │   (sorted so both users generate the same ID)
        ├── If room already exists in rooms Map → return existing roomId
        ├── set(/chat/room/{roomId}/meta, { name, type:DM, creatorId, dmUsers })
        ├── set(/chat/user/{B}/dms/{roomId}, { fromId, fromName, roomId, timestamp })
        │   ↑ DM inbox notification (requires write:/chat/user/*/dms/* scope)
        ├── Add to joinedRoomIds + persist to localStorage
        └── Return roomId → ChatPage switches to it
        │
        v
  User B's client (subscribeDMInbox)
        │
        ├── Subscription: /chat/user/{B}/dms/*
        ├── handleIncomingDM(data, address)
        │   ├── Extract roomId from address
        │   ├── Skip if already in joinedRoomIds AND rooms Map
        │   ├── Add room to local rooms Map
        │   ├── Add to joinedRoomIds + persist
        │   └── Async fetchRoomMeta(roomId) for full dmUsers data
        └── DM appears in B's sidebar
```

On page refresh, `joinedRoomIds` is restored from localStorage but `rooms` is empty. The DM inbox subscription replays cached entries from the CLASP snapshot, repopulating the rooms Map. The early-return guard checks both `joinedRoomIds` and `rooms` to handle this reconnect case.

## Namespace System

Namespaces provide hierarchical room organization (like Discord servers or Slack workspaces):

```
/chat/registry/ns/{namespace}/{roomId}         Room listing within namespace
/chat/registry/ns/{namespace}/{child}/{roomId} Nested namespace
/chat/registry/ns-meta/{namespace}             Namespace metadata
```

Features:
- Nested hierarchy (e.g., `gaming/minecraft/survival`)
- Public/private visibility
- Optional password protection (PBKDF2-SHA256 hashed)
- Path sanitization (prevents traversal and wildcard injection)
- Pin namespaces to sidebar (persisted in localStorage)
