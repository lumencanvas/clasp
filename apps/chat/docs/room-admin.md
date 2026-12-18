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
| | Kick | Clears the member's presence and posts a notice | Creator or an admin (note 1) |
| | Ban / Unban | Writes `/chat/room/{id}/bans/{userId}`; in an encrypted room it also rotates the room key | Creator or an admin, enforced by the relay |
| Danger zone | Delete Room | Removes the room from the public and group listings and leaves it; members already in it keep their copy | Creator |

The relay enforces "creator only" with the write rules in
`deploy/relay/config/chat.json`: a write to a room's `admin/*` or `meta` is
accepted only when `creatorId` in that room's meta names the writer, and a
meta write must itself keep naming the writer as `creatorId` (so a client
bug cannot drop it and lock the creator out). The app sends no meta write
before the room's meta has arrived, and builds each one on the stored meta.

## Known limits

1. **Kick does not work.** A member's presence can be written only by that
   member (scope `write:/chat/room/*/presence/{userId}`), so the relay refuses
   the kick with ERROR 301. The "User was kicked" notice still goes out.
2. **Direct message rooms can be claimed first.** A DM's room id is built
   from the two user ids, so someone who knows both can write its meta
   before either user and become its creator. They cannot read the DM
   unless they also join it, but they can block its meta. This predates
   5.0.
3. **A ban is recorded, not enforced.** The ban list is stored and shown, and
   an encrypted room rotates its key so the banned member cannot read new
   messages. A banned member can still rejoin and post in a plain room. Real
   enforcement needs a relay check that refuses a write when a state entry
   exists (the ban), applied to that member's presence.
4. **Rooms created before 2026-12-18 have no `creatorId` in their meta.**
   Their creator gets ERROR 403 on Promote, rename, visibility and password,
   and cannot repair it from the app, because changing the meta is itself
   creator only. New rooms are fine.

These are tracked in `.internal/ROADMAP.md`.
