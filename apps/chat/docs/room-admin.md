# Room Admin Panel

Every chat room has a settings panel, opened with the gear button at the top
left of the room. Every member sees the invite link. The room's creator and
the admins the creator promoted see the rest; a few controls are the
creator's alone. It is the only admin screen in the CLASP
repo. The relay's own admin API (`--admin-port`: token revocation, entities,
journal queries) has no UI and is used with `curl`; see
[relay CLI reference](../../../docs/reference/relay-cli.md).

![Room settings: invite link, name, visibility, password](images/room-settings.jpg)

![Member management: creator, a promoted admin, kick, ban, delete](images/room-members.jpg)

## What each part does

| Section | Control | What happens | Who can use it |
|---------|---------|--------------|----------------|
| Invite link | Copy | Copies `/chat?join=<roomId>`; opening it joins the room | Anyone in the room |
| Room settings | Room name, Save | Writes the new name to `/chat/room/{id}/meta` and the public registry | Creator |
| | Visibility | Public rooms are listed in Browse; private rooms are reached only by invite link | Creator |
| | Password | Stores a salt and a check value in the room meta (never the password); joiners must type it | Creator |
| Namespace | Assign to | Files the room under a channel group the user has pinned | Creator or an admin |
| Member management | Promote / Demote | Writes or clears `/chat/room/{id}/admin/{userId}` | Creator only, enforced by the relay |
| | Kick | Writes `/chat/room/{id}/kicks/{userId}`; the member's app leaves the room. They may join again | Creator or an admin, enforced by the relay |
| | Ban / Unban | Kicks, then writes `/chat/room/{id}/bans/{userId}`. While banned, the relay refuses the member's writes under the room (except clearing their own presence and typing) and stops sending them its messages. An encrypted room also rotates its key | Creator or an admin, enforced by the relay |
| Danger zone | Delete Room | Removes the room from the public and group listings and leaves it; members already in it keep their copy | Creator |

The relay enforces "creator only" with the write rules in
`deploy/relay/config/chat.json`: a write to a room's `admin/*` or `meta` is
accepted only when `creatorId` in that room's meta names the writer, and a
meta write must itself keep naming the writer as `creatorId` (so a client
bug cannot drop it and lock the creator out). The app sends no meta write
before the room's meta has arrived, and builds each one on the stored meta.
No one, admins included, can kick or ban the room's creator. A banned
admin can no longer kick, ban or unban anyone, themselves included.

A ban uses two relay checks: the write rule for `/chat/room/{id}/**` has a
`state_null` check on the writer's ban record, which also covers values
that arrive empty (stream samples, events without a value); two rules
before it let a banned member still clear their own presence and typing,
so they can leave; and the room's visibility rule has
`unless_set` on the same record, so the relay stops sending them the
room's messages and other data on every path. Like anyone outside the room,
they still see its name, member list and typing (those are public so the
room can be browsed).

## Known limits

1. **A kick is a request.** The kicked member's own app leaves the room; a
   modified client could ignore it. Use Ban to keep someone out.
2. **Direct message rooms can be claimed first.** A DM's room id is built
   from the two user ids, so someone who knows both can write its meta
   before either user and become its creator. They cannot read the DM
   unless they also join it, but they can block its meta. This predates
   5.0.
3. **A banned member's last presence stays listed** until it expires
   (`--param-ttl`; never on a relay run with `--no-ttl`, as the droplet
   setup is) or their app clears it on leaving; other members' apps drop it
   as stale within half a minute.
4. **Rooms created by chat apps before 5.0 have no `creatorId` in their meta.**
   Their creator gets ERROR 403 on Promote, rename, visibility and password,
   and cannot repair it from the app, because changing the meta is itself
   creator only. New rooms are fine.
