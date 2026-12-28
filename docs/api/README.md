# personacore API guide

personacore is a small server that gives a local LLM **characters and memories**.
It sits between a chat front end and an OpenAI-compatible inference server
(LM Studio, `llama serve`, ...). For every turn it builds the prompt itself from the
character's stored persona, personality stats, attributes, memories and recent history,
forwards it upstream, returns the reply, stores the exchange in SQLite, and afterwards
extracts new memories from the conversation in the background.

The HTTP API is the product; the bundled web UI is just its first client and uses
nothing but the routes described here. This guide is for people who want to drive
personacore from their own program or from an existing chat client.

The field-level contract is the OpenAPI document the running server serves
(`GET /openapi.json`). This guide explains how the pieces fit together and does not
repeat every field.

> The rest of the repository documentation is written in Japanese.
> Apart from the license texts, the only other English documents are the top-level README
> ([README.en.md](../../README.en.md)) and the English section of the AI collaboration disclosure
> ([NOTICE-AI-COLLABORATION.md](../../NOTICE-AI-COLLABORATION.md)); design decisions are
> recorded in `docs/adr/`.

## Contents

- [Security model: local only, no authentication](#security-model-local-only-no-authentication)
- [Running personacore without the UI](#running-personacore-without-the-ui)
- [The OpenAPI document and the version header](#the-openapi-document-and-the-version-header)
- [Chat: the OpenAI-compatible endpoint](#chat-the-openai-compatible-endpoint)
- [Using personacore from SillyTavern or Open WebUI](#using-personacore-from-sillytavern-or-open-webui)
- [Managing characters](#managing-characters)
- [Personality stats and drift](#personality-stats-and-drift)
- [Attributes](#attributes)
- [Promises and rules](#promises-and-rules)
- [Memories](#memories)
- [Conversation history](#conversation-history)
- [Upstream inference servers](#upstream-inference-servers)
- [The listening port](#the-listening-port)
- [Errors](#errors)
- [Versioning and compatibility](#versioning-and-compatibility)
- [Walkthrough with curl](#walkthrough-with-curl)
- [Known limitations](#known-limitations)

## Security model: local only, no authentication

personacore **binds only to `127.0.0.1`**. The listen address cannot be configured;
only the port can. There is **no authentication** of any kind.

Binding to `127.0.0.1` keeps other machines out. It does **not** keep out other
programs on the same machine. **Any program running on the same machine can call every
route**, and that includes programs run by other user accounts on that machine.

Those routes include saving an upstream profile, which stores a command line, and
selecting it, which **runs that command** (see
[Upstream inference servers](#upstream-inference-servers)). It also includes reading and
changing every character, memory and conversation.

### Host and Origin checks

To keep web pages open in a browser on the same machine out (for example through DNS
rebinding, or a page on another site sending requests to `127.0.0.1`), personacore
checks the host the request is addressed to and its `Origin` header on **every**
request, API and UI alike. `<port>` below is the port personacore is actually listening
on.

- **`Host`**: if present, it must be `127.0.0.1:<port>` or `localhost:<port>`.
  The name is not case-sensitive. A name with a trailing dot (`localhost.`), any other
  name or address (including `[::1]` and other `127.x.x.x` addresses), a different port,
  or more than one `Host` header is refused. A request without a `Host` header is
  accepted: browsers always send `Host`, so such a request cannot come from a web page.
- **The host in the request target**: an HTTP/2 request (`:authority`) or an HTTP/1.1
  request line with a full URL (`GET http://127.0.0.1:<port>/v1/models`) names the host
  there too. It follows the same rule as `Host`; a request that does not name one there
  is accepted.
- **`Origin`**: if present, it must be `http://127.0.0.1:<port>` or
  `http://localhost:<port>`, with nothing after the port. `Origin: null`, `https`, any
  other origin, or more than one `Origin` header is refused.
- **A missing port means port 80**, in `Host`, in the request target and in `Origin`
  alike: `Host: 127.0.0.1` and `Origin: http://localhost` are accepted only when
  personacore listens on port 80.

A refused request gets **403** with `error.code` `request_origin_not_allowed` (see
[Errors](#errors)); the headers that arrived are written to the server log, not to the
response.

What this means for integrators:

- Call personacore as `http://127.0.0.1:<port>` or `http://localhost:<port>`. Other
  names that resolve to `127.0.0.1` (an entry in the hosts file, for example) are
  refused.
- A program that runs outside a browser can call every route as before; most HTTP
  clients send the `Host` above on their own.
- A web page served from **another origin** cannot send write requests to personacore
  or read its responses from the browser.
  Serve your page through personacore's own origin, or make the calls from a program
  (a server-side proxy that sends the `Host` above and no foreign `Origin`).

These checks only keep out web pages. They are **not authentication**: any program on
the same machine, including one run by another user account, can still call every
route.

**Do not run personacore on a machine you do not trust**, or on a machine shared with
people who should not be able to do the above.

The consequence for integrators: **your program must run on the same machine as
personacore.** Do not put it behind a reverse proxy or port forwarding to expose it;
nothing in the API is designed for that. If personacore ever needs to be reachable from
elsewhere, that will be a separate design decision, and authentication would come with it.

## Running personacore without the UI

The release is a single executable. To run it as an API server only, pass `--no-ui`:

```sh
./personacore --no-ui
```

```powershell
.\personacore.exe --no-ui
```

With `--no-ui` the web UI is not served (`/` answers 404) and no browser is opened.
The API behaves exactly the same with or without the flag.

Other flags: `--no-browser` (serve the UI but do not open a browser),
`--upstream <name>` (start the upstream described by a saved profile, see
[Upstream inference servers](#upstream-inference-servers)), `--fresh` (move the
current database aside and start with an empty one), `--version`.

**Port.** The default port is `8080`. Set `PERSONACORE_PORT` to change it:

```sh
PERSONACORE_PORT=8123 ./personacore --no-ui
```

```powershell
$env:PERSONACORE_PORT = "8123"; .\personacore.exe --no-ui
```

A port can also be saved through the API (`PUT /admin/server/port`, see
[The listening port](#the-listening-port)); it is used from the next start. The order is
`PERSONACORE_PORT`, then the saved port, then `8080`.

If the saved port or `8080` is taken, personacore listens on the next free port, up to
ten above it, and logs a warning. A port set with `PERSONACORE_PORT` is never moved: if it
is taken, personacore stops. So **if your program needs a fixed port, set
`PERSONACORE_PORT`**, or read the actual port from `GET /admin/server`.

The startup log prints the address it listens on (`addr=` on the line that says it has
started listening).

**Where data lives.** By default everything is under a `personacore` directory in the
operating system's per-user data directory:

| OS | Directory |
|---|---|
| Windows | `%LOCALAPPDATA%\personacore\` |
| macOS | `~/Library/Application Support/personacore/` |
| Other Unix | `$XDG_DATA_HOME/personacore/` (or `~/.local/share/personacore/`) |

It holds the SQLite database (`personacore.sqlite`), the upstream profiles
(`upstreams.json`), the name of the last selected profile (`selected-upstream.txt`) and
the saved listening port (`listening-port.txt`, only after a port has been saved).
Only Windows has actually been run.

`PERSONACORE_DB_PATH` moves **only the database**. The upstream profiles stay in the
data directory unless you also set `PERSONACORE_UPSTREAMS` to another file. This matters
when you run a second instance for testing: with only `PERSONACORE_DB_PATH` set, it
still reads your real profiles and selects the profile you last selected (and listens on
your saved port unless `PERSONACORE_PORT` is set). It does not
start that profile's process at launch, but a `POST /admin/upstream/profile` with the
same name, or `--upstream <name>`, starts a process from your real profiles. Setting
`PERSONACORE_UPSTREAMS` to a file that does not exist gives an instance that starts no
upstream and neither reads nor saves a listening port.

**Upstream.** personacore does not ship a model. By default it sends requests to an
OpenAI-compatible server on the same machine (LM Studio's default address); set
`PERSONACORE_LLM_ENDPOINT` to point elsewhere. personacore starts without an upstream,
and the upstream may be started later; only chat needs it. Managing characters,
memories and history works without one.

## The OpenAPI document and the version header

```sh
curl -s "http://127.0.0.1:8080/openapi.json"
```

`GET /openapi.json` returns the OpenAPI document for the running server, including
itself. It is served with `--no-ui` too, because it is part of the API, not of the UI.

- It is **OpenAPI 3.2**. 3.2 is needed to describe the server-sent event stream item by
  item (`itemSchema`). Some tools do not read 3.2 yet.
- Every operation has a one-line English `summary`. The document carries no longer
  descriptions; this guide is the prose.
- Closed sets of values are listed as `enum`. In responses, an `enum` means "the values
  that can be returned today", not a closed promise; see
  [Versioning and compatibility](#versioning-and-compatibility).
- `x-personacore-stability: experimental` marks routes outside the compatibility promise.

**The version header.** Every response to a request that reaches personacore's router
carries the API version:

```
x-personacore-api-version: 1.17
```

That includes errors, 404 and 405 responses, the event stream and `/openapi.json`.
A response **without** `X-Personacore-Api-Version` was not produced by the personacore
API. For example, a request that is not valid HTTP is rejected with 400 by the HTTP
layer before it reaches the router, and that response has no version header.

The API version is separate from the application version: `personacore --version`
names the build, `X-Personacore-Api-Version` names the contract.

## Chat: the OpenAI-compatible endpoint

`POST /v1/chat/completions` follows the OpenAI Chat Completions shape, both
non-streaming (`application/json`) and streaming (`"stream": true`, `text/event-stream`
ending with `data: [DONE]`). `GET /v1/models` lists the characters as models.

### Choosing the character and the conversation: `model`

The `model` field does not name an inference model. It names a **character**, and
optionally a conversation (a "session") of that character:

| `model` | Meaning |
|---|---|
| `aoi` | Continue the latest conversation of the character `aoi`; create one if there is none |
| `aoi@new` | Start a new conversation. Plain `aoi` continues it once one turn has been stored in it |
| `aoi@42` | Continue conversation 42 of `aoi` (it must belong to `aoi`) |

"Latest" means the conversation with messages that was written to most recently.
The conversation is created before the upstream is called, so an `aoi@new` request that
fails (for example with 503 because no upstream is running) still leaves an empty
conversation behind. Plain `aoi` prefers conversations that have messages, so an empty
one is continued only when the character has no other.
`GET /v1/models` lists characters only (the `id` is the handle to put in `model`);
`@new` and `@<session-id>` are accepted but never listed.

The `model` field of every response is `<handle>@<session-id>` for the conversation that
was actually used. Send that value back as `model` to stay in the same conversation even
if another client starts a new one meanwhile.

An unknown character is rejected with 404 before anything is stored. An archived character
(see [Archiving and deleting characters](#archiving-and-deleting-characters)) is rejected
with 409 and `error.code` `model_archived`, also before anything is stored, and is not
listed by `GET /v1/models`.

### What personacore does with your request

personacore keeps the conversation history in its own database and builds the prompt
itself. From the request it uses only these fields:

| Field | What happens |
|---|---|
| `model` | Selects the character and conversation (above) |
| `messages` | **Only the last message whose `role` is exactly `user` is used**, and its `content` must be a string. The content of every other message is not used: all `system` messages, all `assistant` messages, and earlier `user` messages. Every element must still be an object with a string `role`; otherwise the whole request is rejected with 400 (`invalid_body`) |
| `temperature` | Passed to the upstream as is |
| `max_tokens` | Used as an upper bound, capped at the reply reserve (1024 tokens unless the upstream profile sets `response_tokens` on its chat side; a larger value is silently lowered to it). When absent, the reply reserve is sent. `0` is rejected. It must be a non-negative integer (`-1` is rejected with 400) |
| `stream` | `true` streams; absent or `false` does not |

Everything else (`top_p`, `stop`, `presence_penalty`, `n`, `tools`,
`max_completion_tokens`, ...) is accepted and ignored; unknown fields do not cause an
error. In particular `max_completion_tokens` has **no effect**; only `max_tokens` is
read. personacore sends its own fixed sampling settings upstream so that results are
reproducible (an upstream profile can replace the repetition penalty, and can let the
chat side think; see [Upstream inference servers](#upstream-inference-servers)).

If there is no `user` message the request is rejected with 400. If the last `user`
message has non-string content (for example the multi-part array used for images), the
request is also rejected with 400; personacore does not fall back to an earlier message.

The prompt is: a system message built from the character's display name, persona,
attributes, non-zero personality stats, active promises and rules (see
[Promises and rules](#promises-and-rules)), memories **about the user** (selected to fit the
budget; memories about the character itself are not used in the chat prompt, see
[Memories](#memories)) and output-format instruction (`output_format_instruction`, when
set), then the recent history of this conversation from the database, then the text of
your last `user` message. After the fixed part (name, persona, attributes, stats,
instructions) and the reply reserve, the latest exchange of the conversation is kept if
it fits; then the active promises and rules are taken, and if they do not all fit, the
oldest are left out. The room left after that is shared between memories and history,
half each; whatever one side does not use goes to the other, and each drops its oldest
entries first.

After the reply is complete, the pair (your message, the reply) is stored and memory
extraction starts in the background. In streaming mode the pair is stored only when the
stream ended with `data: [DONE]`: when the upstream finished normally, or when
personacore cut a runaway reply (below); **if the client stops the stream, nothing is
stored.** The reply text is returned exactly as the model produced it, except that a
streamed reply cut for running away ends where it was cut.

**If a streamed reply runs away** (a unit of 2 to 64 characters repeated verbatim at
least three times in a row, spanning at least 64 characters; whitespace is ignored),
personacore adds up the length of those stretches as the reply arrives, counting the text
as received (including any thinking leaked into it). When the total reaches 256
characters, it sends the chunk in which that happened, stops reading from the upstream
and closes that connection, then sends a final chunk with an empty `content` and
`finish_reason` `length`, followed by `data: [DONE]`. The turn is stored with the reply as
it was sent up to that point, and it is not retried. The rest of the generation is never
sent or stored. Once the upstream has sent a chunk with a `finish_reason` in an attempt
(it has already ended that attempt), the reply is not cut, even if more text follows.
When an empty reply is retried (below), each attempt is counted from zero.
A non-streaming reply is not cut: it is returned and stored in full.

**If the reply comes back empty** (nothing but whitespace once any leaked thinking is
removed), personacore asks the upstream again with the same request, up to two more
times, and stops at the first reply that is not empty; each extra attempt adds its own
time to the turn. If an empty attempt was cut by the token limit (`finish_reason`
`length`), only one extra attempt is made in that turn. In streaming mode each new
attempt continues the same response: chunks already sent from earlier attempts (for
example whitespace or a closed thinking block) stay, the `finish_reason` and
`data: [DONE]` sent are those of the attempt that was used, and only that attempt is
stored. A stream that ends with `[DONE]` but never sent a `finish_reason` also counts as
empty when it carried no reply text. If the last attempt is also empty, the turn is
stored empty. If an extra attempt cannot be started, the empty attempt before it is
stored as if no retry had been made.

**If the upstream fails in the middle of a stream**, the 200 status has already been
sent. personacore then sends one final event whose `data` is an error object (the same
shape as in [Errors](#errors)) and **does not send `data: [DONE]`**. The chunks sent
before it stay as they were, and the turn is not stored. A stream that ends without
`[DONE]` did not complete.

The response has no `usage` field.

## Using personacore from SillyTavern or Open WebUI

Point the client's OpenAI-compatible connection at personacore:

- Base URL: `http://127.0.0.1:<port>/v1` (or `localhost` instead of `127.0.0.1`; other
  names are refused, see [Host and Origin checks](#host-and-origin-checks)). The
  connection works when the client's own server process makes the request; a request
  made from the client's web page carries that page's `Origin` and is refused. Which
  of the two a client does has **not been verified** by this project.
- API key: personacore does not check it; enter any value if the client requires one.
- Model: the character handle from the model list, or `<handle>@new` if the client lets
  you type a model name.

### The prompt is assembled twice; only personacore's version reaches the model

A chat client builds its own prompt from its character card, system prompt, lorebook
and its copy of the history, and sends that as `messages`. personacore then **throws
almost all of it away**: it keeps only the text of the last `user` message and builds a
new prompt from the character stored in personacore (see the table above). As a result:

- **The client's character card, system prompt, lorebook entries and author's notes have
  no effect** when they are sent as `system` or `assistant` messages or as earlier
  messages. Define the character in personacore (`POST /admin/characters`) instead.
  A near-empty card on the client side is enough.
- **Anything the client adds to the last user message is kept, stored and fed to memory
  extraction.** Features that append instructions or retrieved documents to the user's
  message will end up in personacore's history and memories. Turn them off.
- **Editing or deleting messages in the client does not change personacore's history.**
  Regenerating or "swiping" sends the same last user message again, and personacore
  stores it as another turn. To correct history, start a new conversation (`@new`).
- **Background requests are treated as conversation turns.** If the client sends extra
  requests to the same model (for example to generate a chat title, tags or follow-up
  suggestions), each one becomes a turn in the character's latest conversation and is
  fed to memory extraction. Disable those features or send them to a different model.
- Only `temperature` and `max_tokens` from the client's sampler settings have an effect.
- personacore sends its own conversation history, so the client's context size setting
  does not limit what the model sees; personacore budgets the prompt itself.

The exact names of these settings differ between clients and versions and have **not
been verified** against SillyTavern or Open WebUI by this project. The list above
describes what personacore does with whatever the client sends; check your client's
documentation for where each feature is switched off.

## Managing characters

| Route | Purpose |
|---|---|
| `GET /admin/characters` | List characters, archived ones included (rows that cannot be read are listed separately under `unreadable`) |
| `POST /admin/characters` | Create a character (201) |
| `PATCH /admin/characters/{handle}` | Change some fields, or archive or restore the character (`archived`). Fields you omit are unchanged; `null` clears `output_format_instruction`, `stat_drift_mode` and `response_length` and leaves the other fields unchanged |
| `DELETE /admin/characters/{handle}` | Delete a character for good (204). Allowed when it has no conversation or when it is archived; otherwise refused with 409 |
| `POST /admin/characters/{handle}/copies` | Create a new character from this character's settings (201). Nothing that grew out of its conversations is copied; see [Copying a character](#copying-a-character) |

The **handle** (`handle`) is the identifier used in URLs and in `model`. It is fixed at
creation and cannot be changed; it may not contain `@`. The **display name**
(`display_name`) is what the model is told the character is called, and can be changed.
`base_persona` is the free-text description of the character. Every free-text field has
a length limit, so one oversized value cannot make every later prompt exceed the budget.

There is no `PUT` on a character (405): replacing a character wholesale is not offered.

All `/admin` request bodies reject unknown fields with 400, so a misspelled field name
is reported instead of silently ignored. (`/v1/chat/completions` is the opposite: it
accepts unknown fields, as OpenAI clients expect.)

### Response length target

`response_length` gives a character a target length for its replies, as a lower and an
upper number of characters: `{"min": 200, "max": 400}`. Both numbers are required
and must be whole numbers; a missing number, a negative or fractional one, or an unknown key
is refused with 400 `invalid_body`. Within that, 1 ≤ `min` ≤ `max` ≤ 9999; otherwise the
request is refused with 400 (`response_length_too_small`, `response_length_too_large` or
`response_length_inverted`).
`null` (the default) means no target. When a target is set, one line asking for replies of
about that length is added at the end of the chat prompt; with no target the prompt is
unchanged. A change takes effect from the next turn.

It is a target, not a limit: replies often run past the upper number, and nothing is cut.
It also does not bring back replies that have already become short in an ongoing
conversation; start a new conversation for that. The line is written in Japanese.

### Archiving and deleting characters

Removing a character takes two steps, so that one mistaken request cannot lose its
conversations and memories:

1. **Archive** it: `PATCH /admin/characters/{handle}` with `{"archived": true}`. The
   character's `archived_at` becomes the time it was archived (it is `null` while the
   character is not archived; archiving it again keeps the first time). An archived
   character is not listed by `GET /v1/models`, and chat requests for it are rejected
   with 409 (`model_archived`). **Nothing else changes**: its conversations, memories,
   stats, attributes, promises and rules are kept, and the admin routes (conversation
   history, memories, stats, attributes, promises and rules, drift) still answer for it,
   including the ones that write (replacing stats or attributes, correcting a memory,
   writing or ending a promise or rule, marking a reply). A chat turn that was already past
   this check when the character was archived is still stored. `{"archived": false}`
   restores it. `null` or leaving the field out keeps the current state. The handle stays
   in use while the character is archived, so creating another character with the same
   handle is refused with 409.
2. **Delete** it: `DELETE /admin/characters/{handle}`. For an archived character this
   **permanently deletes the character together with everything that belongs to it**:
   conversations, messages, memories, stats, attributes and their history, promises and
   rules and their history, drift votes and proposed axes. No backup is kept; copy the
   database file first if you want one. After that the handle can be used again.

A character that has never had a conversation (not even an empty one left by a failed
`<handle>@new` turn) can still be deleted directly, without archiving it first. A character that has conversations and is not archived is refused
with 409 and `error.code` `character_has_sessions`, and nothing is deleted.

There is no route that deletes a single conversation.

### Copying a character

To start over with a character, copy its settings into a new character:
`POST /admin/characters/{handle}/copies` with a body of `{"handle": "<new handle>"}`.
`display_name` may be added to give the new character a different display name; when it is
left out, the new character has the same display name as the original. No other fields are
accepted (400 `invalid_body`): change the copy afterwards with `PATCH` or
`PUT .../stats` if you want it to differ.

The new character gets the original's current settings: `display_name`, `base_persona`,
`output_format_instruction`, `stat_scale`, `stat_drift_mode`, `axis_discovery_slots`,
`response_length`, the current stats (axes and values) and the current attributes. It does
**not** get anything that grew out of the original's conversations: conversations and
messages, memories, drift votes and accumulated pressure, promises and rules, proposed axes,
or the history of attribute changes. The new character's attribute history starts with the
copied values.

The response is 201 with the new character, in the same shape as creating one. The new handle
follows the same rules as when creating a character (400 for a handle that is not allowed,
409 `character_already_exists` when it is taken); 404 `character_not_found` when the original
does not exist. An archived character can be copied; the copy is not archived. The original is
not changed in any way, and a failed copy leaves nothing behind. If a stored value of the
original cannot be read (for example after the database was edited by hand), the copy is
refused with 500 rather than copying the rest. To put the original away
after copying it, archive it with `PATCH` as described above. There is an example in the
[walkthrough](#walkthrough-with-curl).

## Personality stats and drift

| Route | Purpose |
|---|---|
| `GET /admin/characters/{handle}/stats` | Get the stats |
| `PUT /admin/characters/{handle}/stats` | Replace all stats at once |
| `GET /admin/characters/{handle}/drift` | How the stats are drifting: accumulated pressure per axis, recent votes and the effective drift mode |

A character has a list of named axes, each with an integer value from 0 to the
character's `stat_scale`. Axes with value 0 are **left out of the chat prompt entirely**
(writing "Passion: 0" makes models overplay the absence of passion).

**Drift** lets the stats change slowly as the conversation goes on. How it runs is set
per character with the `stat_drift_mode` field on `POST /admin/characters` and
`PATCH /admin/characters/{handle}`:

| `stat_drift_mode` | Meaning |
|---|---|
| `"off"` | Drift does not run |
| `"shadow"` | Drift is evaluated and recorded, but the stats do not change |
| `"on"` | Drift runs and changes the stats |
| `null` | Follow the server default (`PERSONACORE_STAT_DRIFT`, off when unset) |

A change takes effect from the next turn and does not reset anything that has
accumulated. `GET /admin/characters/{handle}/drift` reports the effective mode, whether
it came from the character or the server default, and the server default itself.

`GET /admin/characters/{handle}/axis-candidates` lists new axes that drift has
proposed. It is **experimental** (see [Versioning and compatibility](#versioning-and-compatibility)).

## Attributes

| Route | Purpose |
|---|---|
| `GET /admin/characters/{handle}/attributes` | Get the attributes |
| `PUT /admin/characters/{handle}/attributes` | Replace all attributes at once |
| `GET /admin/characters/{handle}/attributes/revisions` | The history of changes to the attributes |

Attributes are short key/value facts that are always in the prompt, each marked as being
about the user or about the character (`subject`). `PUT` replaces the whole set: an
attribute you leave out is removed. Every change is recorded. The revisions route
returns only the most recent changes, up to a fixed limit, and says how many there are
in total (`total_revisions`); there is no paging, so older changes cannot be read
through the API.

## Promises and rules

| Route | Purpose |
|---|---|
| `GET /admin/characters/{handle}/agreements` | List the promises and rules, active and ended, in the order they were written |
| `POST /admin/characters/{handle}/agreements` | Write one by hand (201). It starts active |
| `POST /admin/characters/{handle}/agreements/{agreement_id}/transitions` | End one: `{"state": "fulfilled"}`, `"broken"` or `"withdrawn"` |
| `GET /admin/characters/{handle}/agreements/transitions` | The history of the promises and rules: when each was written and ended |
| `POST /admin/characters/{handle}/agreements/{agreement_id}/adoption` | Adopt a proposed one, optionally editing `content`, `kind` or `keeper` first. It becomes active |
| `POST /admin/characters/{handle}/agreements/{agreement_id}/rejection` | Reject a proposed one. It stays in the list as `rejected` |

A character can keep promises (`kind: "promise"`, something to do once) and rules
(`kind: "rule"`, something to keep doing), written as short statements. Each one says who
keeps it (`keeper`): the user, the character, or both. **Active ones are in the chat
prompt on every turn**, grouped by who keeps it; ended ones are not. They are placed
before memories and history, but if the context window is too small for all of them,
the oldest active ones are left out of that turn. The list reports what happened on the
character's most recent turn as `last_turn` (`included` and `dropped` counts and the
time); it is `null` until the character has had a turn since personacore started.

Ending one does not delete it: it stays in the list with its new `state`, and every
change is recorded in the history. There is no route that edits or deletes a promise or
rule; to change one, end it and write a new one. Only deleting the whole character
removes them.

The number of active ones is limited (the list says the limit as `active_limit`). When
the limit is reached, writing another is refused with 409 and `error.code`
`agreement_limit_reached`, and nothing is stored; end an old one first. Ending one that
is not active (already ended, proposed or rejected) is refused with 409
(`agreement_not_active`). The history route returns only the most recent changes, up to a
fixed limit, together with their total count (`total_transitions`).

**Proposals.** After each chat turn, in the background and after memory extraction, the
sub model looks at that turn for a new promise or rule and, one turn later, checks what it
found (with one more check when the first two disagree). These requests go to the sub model
one at a time, in the same background queue as memory extraction, and are skipped for that
turn when the background is still busy with the previous turn or when a request would be
too large for the sub model's window. What survives the checks is stored as `proposed`,
together with the conversation it came from (`source_session_id`). **Proposed ones are not
in the chat prompt and do not count toward `active_limit`.** List them with the list route
(their `state` is `proposed`). Rejected ones stay in the list as `rejected`, and the
proposals that are already in the list (proposed, rejected or active) are shown to the
check so that the same one is not proposed again.

Adopting a proposal makes it active (send `{}` to adopt it unchanged, or any of `content`,
`kind` and `keeper` to change them first); it is refused with 409 `agreement_limit_reached`
when the limit is reached (the same refusal as for writing one: end an old one first, and the
proposal stays proposed). Rejecting it keeps it in the list as `rejected`. Both are
recorded in the history. Adopting or rejecting something that is not proposed is refused
with 409 (`agreement_not_proposed`). Proposals always have `kind: "rule"` (the check does
not tell promises from rules, so the kind of a proposal is not a judgement); edit it when
you adopt one if needed. The proposals are a help, not a record: the model misses many
promises and rules, so writing them by hand is still the main way.

## Memories

| Route | Purpose |
|---|---|
| `GET /admin/characters/{handle}/memories` | List current memories; add `?include=superseded` to also list the most recent of the ones that were replaced |
| `POST /admin/characters/{handle}/memories/{memory_id}/corrections` | Replace a memory with a corrected version (201) |

Memories are extracted automatically from conversations in the background after each
turn. Each memory says whether it is about the user or about the character (`subject`).
**Only memories about the user (`subject: user`) are used in the chat prompt.** Memories
about the character are still extracted, listed here and used by background requests,
but not in the chat prompt (they carried the character's own stock phrases back into
every reply). Because a correction states the `subject`, correcting a memory to the
other subject moves it into or out of the chat prompt.

**Memories are never deleted or edited in place.** A correction **appends** a new memory
and marks the old one as superseded by it. Only memories that have not been superseded
are used. The superseded ones are kept in the database, so the history of
what the character believed is not lost. `?include=superseded` returns only the most
recently written of them (by when the memory was written, not when it was replaced), up
to a fixed limit, together with their total count (`total`); there is
no paging, so older superseded memories cannot be read through the API. There is no route
that deletes or rewrites a memory, on purpose. The only way memories go away is deleting
the whole character (see [Archiving and deleting characters](#archiving-and-deleting-characters)).

## Conversation history

| Route | Purpose |
|---|---|
| `GET /admin/characters/{handle}/sessions` | List the newest conversations of a character. The first entry is the one that plain `<handle>` continues |
| `GET /admin/characters/{handle}/sessions/{session_id}/messages` | Read one page of a conversation |
| `POST /admin/characters/{handle}/sessions/{session_id}/marks` | Put a mark on a reply, or take one off |

Conversations are written only by chat turns: there is no route that writes, edits or
deletes a message. Marks (see [Marks on replies](#marks-on-replies)) are kept apart from the
messages and do not change them.
The list of conversations returns only the newest ones, up to a fixed limit, and says how
many there are in total (`total_sessions`); there is no paging, so older conversations
cannot be listed through the API (a known conversation id can still be read).
Each message carries the reply exactly as the model produced it (`raw_content`) and,
for replies, personacore's split into dialogue and narration.

Each reply also says what produced it (`origin`): the upstream profile that was selected
(`profile`), the model that was requested (`model`), the name the upstream gave for itself
(`answered_name`, `null` when it is not known or, once cut, is longer than 512 bytes), and, when
personacore started the upstream, the file name of the model file (`gguf`) and the
arguments that change the model's weights or internals (`adapters`, with file names only;
the five argument names it can hold are the `enum` of `ReplyOriginAdapter.arg` in the
OpenAPI document). `model` and `answered_name` are cut to the file name only when they look
like a path; a `vendor/model` name is kept as it is.

`origin.sent` holds these values as personacore sent them upstream for that turn, not as
they are written in the profile: `temperature`, `repeat_penalty`, `presence_penalty`,
`reasoning_effort`, `max_tokens` and `end_token_bias`. `temperature`, `max_tokens` and
`end_token_bias` are `null` on turns where they were not sent. The other sampler settings
(`top_k`, `top_p`, `min_p`) are not recorded.

The profile's endpoint and key fields are not recorded, and nothing is read from `args` but
those five arguments. This is a narrow pick, not a filter that finds
secrets: whatever is written as the value of one of those arguments is kept as a file name
unless it starts with `-`, even when it is a key meant for the argument before it, and a
directory name that contains a comma can leave a part of itself behind. A `model` or
`answered_name` that does not look like a path is not cut: this includes a relative path
written with `/` that does not end in `.gguf`, such as `models/sub/foo.bin`.

`origin.empty_retries` is how many times personacore asked the upstream again, on its own,
because the reply came back with no text (0 to 2; a retry whose request failed still
counts). It is `0` when no retry was needed, and `null` for replies written before API `1.16`.

`origin` is `null` for the user's messages, for replies written before API `1.14`, and for a
value that cannot be read; the conversation itself is not affected by an unreadable `origin`.

Messages are paged: the response says which `limit` it used and whether older messages
exist (`has_older`). To read further back, pass `?before=<id>` with the id of the oldest
message you already have. You may pass `?limit=` up to a maximum; a larger value is
rejected with 400 rather than silently cut.

### Marks on replies

You can put marks on the character's replies to note what you thought of them, for example
to compare models or settings later. There are eight kinds, always listed in this order:

| `kind` | Meaning |
|---|---|
| `refused` | The reply refused |
| `too_long` | Too long |
| `too_short` | Too short |
| `out_of_voice` | Not in the character's voice |
| `unnatural_wording` | The wording is unnatural |
| `confused_identity` | The character mixed itself up with the user |
| `good` | A good reply, worth keeping as an example |
| `empty_reply` | The reply was empty (added in API `1.16`) |

A reply can carry several marks at once. There is no free-text note.

To put a mark on, or take it off, send:

```
POST /admin/characters/{handle}/sessions/{session_id}/marks
{"message_id": 12, "kind": "refused", "marked": true}
```

All three fields are required. `marked: true` puts the mark on and `marked: false` takes it
off. **Sending the same request again gives the same result**: putting on a mark that is
already there, or taking off one that is not there, still succeeds and changes nothing (the
time a mark was first put on is kept). The response is the reply's marks after the change:

```json
{"character": "aoi", "session_id": 3, "message_id": 12, "marks": ["refused", "too_long"]}
```

`message_id` is the `id` of a message in that conversation, as returned when reading it.
Each message read from `GET …/messages` carries `marks`: an array of the kinds put on that
reply, in the order of the table above. It is an empty array for the user's messages and for
replies without marks. Marks can be put on the conversations of archived characters too.

**Marks do not affect the conversation.** Nothing personacore sends to the upstream reads
them: not the chat prompt, not memory extraction, not summaries, not personality drift.
Putting a mark on does not change which conversation is the newest, and does not change the
message. Marks are deleted together with the conversation when the character is deleted,
and are not copied when the character is copied.

| Refusal | Response |
|---|---|
| The conversation is not this character's, or does not exist | 404 `session_not_found` |
| `message_id` is not a message of that conversation (another conversation's, another character's, or no message) | 404 `message_not_found` |
| `message_id` is one of the user's messages | 400 `message_not_a_reply` |
| `kind` is not one of the eight kinds | 400 `mark_kind_unknown` |
| A field is missing, of the wrong type, or not known | 400 `invalid_body` |

A future version may add kinds. If the database holds a kind this version does not know (for
example after opening it with an older personacore), that mark is left out of `marks` and the
rest of the conversation reads as usual.

## Upstream inference servers

| Route | Purpose |
|---|---|
| `GET /admin/upstream` | What personacore knows about its upstreams: endpoint, model, what the upstream answered, whether personacore started it |
| `POST /admin/upstream/check` | Ask both upstreams now whether they answer; returns the same body as `GET /admin/upstream` |
| `GET /admin/upstream/profiles` | The saved upstream profiles (`upstreams.json`) |
| `PUT /admin/upstream/profiles/{name}` | Create or replace one profile; allowed only when the profiles live in the default place |
| `POST /admin/upstream/profile` | Switch to a saved profile while running, by name |
| `POST /admin/upstream/trial` | Start a short check of the selected upstreams (see [A short check of the upstreams](#a-short-check-of-the-upstreams)) |
| `GET /admin/upstream/trial` | The running check, or the last one |
| `DELETE /admin/upstream/trial` | Stop the running check |

A profile describes an upstream: where it listens, which model it serves, and optionally
how personacore should start it (for example `llama serve` with a model file).
personacore can use one upstream for chat and a second one for background work
(memory extraction and drift).

A profile can also state each upstream's context length (`context_tokens` in
`upstreams.json`) for upstreams that do not report it. Such a value is used as is: it
takes precedence over `PERSONACORE_CONTEXT_TOKENS`, it follows the profile when you
switch, and personacore never replaces it with what the upstream reports (the upstream
is still asked right after launch, every five minutes, right after a switch, once a
started upstream has loaded, and on `POST /admin/upstream/check`, but only to record
what it says).

The profile API carries this field on each side of a profile: `GET /admin/upstream/profiles`
lists it (`null` when not written), and `PUT /admin/upstream/profiles/{name}` accepts it
(omit it or send `null` to leave it unwritten, which removes it from the file). An integer
from 0 to 2^64−1 that is not larger than the response reserve (1024 tokens, or the side's
`response_tokens` when that is larger; see below), or does not fit in 32 bits, is refused with 422 `upstream_profile_invalid`, reason `context_tokens_unusable`,
before anything is written. A value that is not a non-negative integer, or is larger than
2^64−1, cannot be read as a request and is refused with 400.

A profile can also change the repetition penalty personacore sends to an upstream
(`"sampling": { "repeat_penalty": 1.0 }` on a side in `upstreams.json`). Only the value
written replaces personacore's default (1.1); a side without `sampling` sends exactly what
it sent before. `repeat_penalty` is the only sampler accepted (the other samplers, such as
`top_k`, are refused by name, reason `unknown_sampling_key`; `reasoning_effort`, which is not
a sampler, is described below), and it must be a number from
0.5 to 2 (otherwise reason `sampling_unusable`); both are checked when the profiles are
read. If a profile has no background side (`sub`), the chat side's value is used for
background work too; a background side without `sampling` uses the default. The value
follows the profile when you switch. The profile API carries `sampling` on each side; see
below.

The chat side (`main`) of a profile can also let the upstream think, and give the reply
more room (`"sampling": { "reasoning_effort": "low" }` and `"response_tokens": 2048` in
`upstreams.json`). `reasoning_effort` accepts `"none"` (the default, sent when nothing is
written) and `"low"` only; any other value is refused when the profiles are read (reason
`sampling_unusable`). It is sent only with chat requests: background work always sends
`"none"`, even when the profile has no background side. `response_tokens` is a positive
integer that fits in 32 bits (otherwise reason `response_tokens_unusable`); it becomes the reply reserve of chat
requests (the cap on `max_tokens`, and the room kept out of the prompt budget) instead of
1024, while background work keeps its own limits. It must be smaller than the explicit
context length (`context_tokens` on the same side, otherwise reason
`context_tokens_unusable`; or `PERSONACORE_CONTEXT_TOKENS`, otherwise the profile is
refused at startup and when you switch to it). When the context length is only known from
asking the upstream and is not larger than `response_tokens`, personacore falls back to
1024 and logs a warning; a reported context length of 1024 or less is still not used, even
when `response_tokens` is smaller. While the context length is not known (the upstream did
not answer, or a switch has not asked it yet), personacore uses 1024 instead of
`response_tokens`, and goes back to `response_tokens` once the context length is known.
Both keys may only be written on the chat side; written on the
background side (`sub`), the profile is refused (reason `main_face_only`). Both follow the
profile when you switch, and the startup and switch log says what is sent (whether the
upstream actually thought is not something personacore can see).

The chat side (`main`) can also lower the end token in conversations that have shrunk
(`"sampling": { "end_token_bias": { "token": 248046, "bias": -3.0 } }` in `upstreams.json`;
see ADR-0066). `token` is the number of the model's end token (an integer from 0 to
2^32−1) and `bias` is added to its logit (a number from −10 up to, but not including, 0).
personacore has no default for either: the number depends on the model's tokenizer, and
248046 is the end token of the one model this was measured on (Qwen3.8-Flash-Next). Check
the number for your model before writing it. Both are required; a
missing or out-of-range value is refused with reason `sampling_unusable`, a key other than
`token` and `bias` with reason `unknown_sampling_key`, and the key written on the background
side with reason `main_face_only`. personacore sends `logit_bias` (`{"<token>": <bias>}`)
with a chat request only when all of these hold: the side has `end_token_bias`, the
character has a response length target (see [Response length target](#response-length-target)),
and at least one stored reply of **that conversation** has fewer characters (Unicode scalar
values of the reply as received) than the target's lower bound. Once that is true, it stays
true for the rest of the conversation. Background work never gets it, even when the profile
has no background side, and the chat request is otherwise unchanged. It follows the profile
when you switch.

The profile API carries `sampling` and `response_tokens` on each side of a profile.
`GET /admin/upstream/profiles` always lists both: `sampling` holds only the keys written
(for example `{ "repeat_penalty": 1.0, "reasoning_effort": "low" }`), and is `null` when
nothing is written, including a written `"sampling": {}`; `response_tokens` is the written
integer or `null`. Defaults (1.1, `"none"`, 1024) are not filled in. In
`PUT /admin/upstream/profiles/{name}` both fields are optional, and leaving a field out is
not the same as sending `null`:

| In the request | What the save does |
|---|---|
| Field left out | Keeps the value already written for that profile and side (even when the endpoint or model changes; a written `{}` is kept as is) |
| `null` | Removes the key from the file |
| A value | Replaces the value |

`sampling` is replaced as a whole: sending `{ "repeat_penalty": 1.2 }` to a side that has
`{ "repeat_penalty": 1.05, "reasoning_effort": "low" }` leaves no `reasoning_effort`.
To change one key, read the profile list and send the whole object back. Sending `{}` is
the same as sending `null`. The values are checked with the same rules as when the
profiles are read, before anything is written, and a value that is not usable is refused
with 422 `upstream_profile_invalid` and the same `key` and `reason` as above; this includes
values of the wrong type, such as a negative or quoted `response_tokens` (only a body that is
not JSON, a field the request does not know, or another field of the wrong type, is refused
with 400). When `response_tokens`
is not smaller than `context_tokens` on the same side, `key` is `context_tokens`. The pair
with `PERSONACORE_CONTEXT_TOKENS` is not checked when saving (the save does not read
environment variables); it is checked at startup and when you switch. A saved value does
not reach a running upstream until you switch to that profile again (the same name is
enough).

A profile can also carry a key for each upstream (`api_key` in `upstreams.json`) for
upstreams that require one. personacore then sends `Authorization: Bearer <key>` with
every request to that upstream (model list, chat, and token counting). The key belongs
to one side of a profile: if the background side (`sub`) has no key, nothing is sent to
it, even when the chat side has one. There is no environment variable for the key. A key
must be 1 to 4096 bytes of visible ASCII (no spaces or line breaks). A side with a key
must not put user information in its endpoint (`http://user:pass@host`), because two
`Authorization` headers would be sent; such a profile is refused when the profiles are read.
The key is stored in plain text in `upstreams.json`; remove it before giving the file to
someone else.

**When a side with a key points to a plain `http://` endpoint on another machine, the key
crosses the network unencrypted.** personacore checks where it is about to connect, every
time it opens a connection:

- `https://` endpoints and loopback endpoints (`127.0.0.0/8`, `::1`, `localhost`) are used
  as before.
- If every address is loopback or on the local network (`10.0.0.0/8`, `172.16.0.0/12`,
  `192.168.0.0/16`, `169.254.0.0/16`, `fc00::/7`, `fe80::/10`), the key is sent with a
  warning.
- If any address is outside those ranges (this includes `100.64.0.0/10`), the key is sent,
  with a warning, only when that side says `"allow_key_over_plain_http": true` in
  `upstreams.json`. Otherwise nothing is sent: the request stops before connecting, and chat
  answers 502 with `error.code` `upstream_key_not_approved` (in both the non-streaming and
  the streaming form). This is different from `upstream_unauthorized`: the upstream never
  saw the key.
- For a host name, the decision uses the addresses that name resolves to when the
  connection is opened, so a name that later resolves elsewhere is checked again.
- Requests on a side with a key and a plain `http://` endpoint that is not loopback do not
  go through an HTTP proxy (such as `HTTP_PROXY`), because the proxy, not the checked
  address, would receive the key.

`allow_key_over_plain_http` must be `true` or `false`; anything else is refused when the
profiles are read (reason `not_a_boolean`). It belongs to one side of a profile, like the
key. `GET /admin/upstream/profiles` lists it for each side (`false` when it is not
written). In `PUT /admin/upstream/profiles/{name}`, send `true` to write the approval
(also when the save changes the endpoint: the client asked for the new address), send
`false` to remove it, or omit it (or send `null`) to keep the value already written for
that profile and side **only when that side's `endpoint` is unchanged** (compared as
written); when such a save changes the endpoint, the approval is removed, because it was
given for the old address. **A side that has no key after the save never keeps an
approval**, whatever the request says (it is dropped, not refused): otherwise a key added
later to the same address would be sent as already approved.

`GET /admin/upstream` reports this for each side as `key_over_plain_http`:
`local_network`, `approved` (sent outside with the approval) or `not_approved` (not sent).
**The field is omitted when there is nothing to warn about** (no key, `https://`, loopback,
or a host name that has not been resolved yet). Like `unauthorized`, it is updated by
model list requests; for an address written as an IP address it is known from the start.

**The key is never returned by the API.** `GET /admin/upstream/profiles` lists, for each
side, `api_key_set` (whether a key is written) and `api_key_hint` (its last four
characters, or `null` when no key is written or the key is shorter than eight
characters). In `PUT /admin/upstream/profiles/{name}`, `api_key` works differently from
the other fields: **omit it to keep the key that is already saved for that profile and
side**, send `null` to remove it, or send a string to replace it. So a client that only
edits the other fields keeps the key. An unusable key is refused with 422
`upstream_profile_invalid`, reason `api_key_unusable` (`key` is `api_key`); a key on a
side whose endpoint carries user information is refused with reason
`api_key_with_userinfo` (`key` is `endpoint`).

When an upstream refuses the key (it answers 401 or 403), chat answers 502 with
`error.code` `upstream_unauthorized` instead of `upstream_failed`, in both the
non-streaming and the streaming form. `GET /admin/upstream` reports, for each side,
`unauthorized`: `true` when the last model list request to that upstream was refused
this way. It reflects model list requests only; `check_result` (below) says whether one
has been made yet.

personacore asks each upstream for its model list at launch (for a side whose profile
states its context length, right after launch, without delaying it; a side that
personacore starts itself is asked once it has loaded), every five minutes, and when
you send `POST /admin/upstream/check`. `GET /admin/upstream` reports,
for each side, when the last request was made in `checked_at` (RFC 3339, `null` before
the first one) and how it went in `check_result`:

| `check_result` | Meaning |
|---|---|
| `not_checked` | Not asked yet (`checked_at` is `null`) |
| `answered` | The upstream answered |
| `no_answer` | No answer: not reachable, or silent until the request was cut off |
| `no_model_list` | The upstream was reached, but its model list could not be read (for example, it has no model list endpoint). A model list is optional for an upstream, so chat may still work |
| `refused` | The upstream refused the key (`unauthorized` is `true`) |
| `key_not_sent` | The key was not sent, because sending it unencrypted outside the local network is not approved |

`POST /admin/upstream/check` asks both sides at once and answers when both requests
have finished (each is cut off after a few seconds if the upstream stays silent). If a
check of both sides is already running, it waits for that one and returns its result
instead of asking again (if that check does not finish, for example because its own
request was cancelled, it asks itself); it does not answer 409.

**When a profile says how to start its upstream, selecting it starts that process,
which loads a model onto the GPU.** When the profiles live in the default place, the
last profile you selected (with `--upstream <name>` or `POST /admin/upstream/profile`)
is remembered and selected again at the next launch without any flag.

**A profile selected again this way is not started at launch.** Its endpoint, model and
context length are loaded, but the process is not started, because something else may
be using the GPU by then. To start it, send `POST /admin/upstream/profile` with the same
name. This is the same request as a switch: one at a time, 409 while another switch is
running, and the request finishes even if the client disconnects. Until then, chat
answers with the same upstream error as while a model is loading (503
`upstream_unavailable`). `--upstream <name>` still starts the process at launch.

`GET /admin/upstream` reports, for each of the two upstreams, what personacore has done
with it in `launch.state`:

| `launch.state` | Meaning |
|---|---|
| `external` | personacore does not start this upstream (no model file in the profile, or no profile) |
| `not_started` | The profile says how to start it, but it has not been started yet; the same-name `POST /admin/upstream/profile` starts it |
| `loading` | Started, not answering with the model yet (`launch.since` is when it was started) |
| `ready` | Answering with the model file it was started with (`launch.answered_name`) |
| `failed` | Exited on its own, answered with another model, or could not be started (`launch.reason`, `launch.log`) |
| `stopped` | Stopped by personacore when it shut down |

The same response also carries `selected_profile`: the name of the profile currently
selected, which is the one chosen at launch (`--upstream <name>` or the remembered name)
or the name of the last switch that was accepted. A refused switch (404, 409, 422) does
not change it. It is `null` when no profile has been selected (the launch used the
environment variables and nothing has been switched since). The built-in UI's start
button sends this name to `POST /admin/upstream/profile` when the main upstream is
`not_started`; a client of your own can do the same.

Sending the name of the profile that is already selected, when nothing is `not_started`
and the profile has not been edited since, leaves the processes personacore started as
they are. That includes one that is `failed` because it exited on its own or answered
with another model; to start it again, switch to another profile and back. An upstream
that is `failed` because it could not be started at all (for example, the command does
not exist) is started again by sending the same name.

**`PUT /admin/upstream/profiles/{name}` accepts a command, its arguments, a model file,
an endpoint, a model name and a context length, and saves them.** Selecting that profile with
`POST /admin/upstream/profile` then **runs the saved command**. So anything that can call
the API can make personacore run a program of its choosing; see
[Security model](#security-model-local-only-no-authentication). The switch request
itself carries only a profile name.

### A short check of the upstreams

`POST /admin/upstream/trial` (no request body) runs a short check of the two upstreams
that are selected now, and answers 202 at once; the check runs on without the request.
It sends a made-up character and conversation, never your characters, conversations or
memories, and writes nothing to the database:

- **Chat side:** four turns with `reasoning_effort` `"none"`, then the same four turns
  with `"low"`, streamed, built the same way as a chat request (the same prompt assembly,
  reply reserve and samplers). The end-token adjustment of long conversations
  ([ADR-0066](../adr/0066-the-end-token-is-lowered-once-a-session-has-shrunk.md)) is not
  applied, and an empty reply is not asked again. It records, for each turn, whether the
  reply was empty, was cut at the reply reserve, or leaked thinking, plus the generated
  token count (when the upstream reports it) and the time to the first character. A turn
  whose request to the upstream failed has `failed: true`; a turn whose request did not
  fit the chat budget has `over_budget: true` and was never sent. Either ends the chat
  side.
- **Background side:** memory extraction on three fixed exchanges, twice each, with the
  same request and parser as real extraction. It records whether each run was cut and
  whether the fact the user mentioned was picked up. A failed run ends the background side.

`GET /admin/upstream/trial` returns `{"trial": null}` before the first check, or the
running or last check:

| Field | Meaning |
|---|---|
| `state` | `running`, `finished` or `stopped` |
| `stopped_by` | `null` unless stopped. `reply` (a chat request came), `switch` (a switch started changing an upstream), `requested` (`DELETE`), `shutdown` (the server stopped) or `interrupted` (the check ended without recording its end; this is not expected to happen) |
| `stage` | `conversation` (the chat side), `extraction` (the background side) or `done`. A stopped check keeps the stage it stopped in |
| `done`, `total` | How many turns and runs are done, out of 14 |
| `main`, `sub` | The model names and limits it ran with |
| `conversation` | Every turn, including the reply itself |
| `extraction.state` | `pending` (not started), `running`, `tested` (every run was sent) or `untested` (it could not run to the end) |
| `extraction.untested_because` | `null` unless `untested`. `unavailable` (the background upstream could not answer when the check started; nothing was sent), `over_window` (a request did not fit the background upstream's context) or `failed` (a request to it failed). Runs done before that are kept |
| `extraction.runs` | Every run, including the reply itself |
| `findings` | Once `finished`: each with a `kind` (below) and a sentence to show as it is. Empty otherwise |
| `candidates` | Once `finished`: `response_tokens` and `reasoning_effort` values to write in the profile yourself, or `null` |

| `findings[].kind` | Meaning |
|---|---|
| `body_failed` | A request to the chat upstream failed, so the chat side ended there |
| `request_over_budget` | A chat request did not fit the context and reply reserve, so the chat side ended there. Nothing was sent; it is not the upstream's fault |
| `response_tokens` | A reply was cut, or three times the largest generated count is above the reply reserve. Comes with a candidate, or with the reason there is none |
| `reasoning_effort` | Only one of `none` and `low` had an empty, cut or leaking reply, and the profile has the other one. The candidate is the one without trouble |
| `reasoning_effort_kept` | Only one of `none` and `low` had trouble, and the profile already has the one without trouble. Keep it as it is |
| `reply_trouble` | Both `none` and `low` had an empty or leaking reply. Changing the effort is not expected to help |
| `memory_at_risk` | A memory extraction run was cut at its limit |
| `memory_missed` | A run that was not cut still missed the fact the user mentioned (runs that were cut are counted only by `memory_at_risk`) |
| `memory_untested` | The background side could not run to the end (see `extraction.untested_because`) |
| `nothing_found` | None of the above. A short check cannot say a long conversation will be fine |

The check never changes a profile. The result is kept in memory only: it is gone after a
restart, and discarded by a switch that touches either upstream, including a switch that
changes only the sampling values of a side. Only a switch that changes nothing at all keeps
it.

`DELETE /admin/upstream/trial` stops the running check, waits until it has stopped, and
returns what it got so far. When nothing is running it returns the last result with 200.

Chat always comes first. A chat request that passes input validation (a known character
and session, an acceptable `max_tokens`) stops a running check (`stopped_by: "reply"`),
waits until it has stopped, then is sent to the upstream and answers as usual. A request
refused by input validation leaves the check alone; one refused later (for example because
the prompt does not fit the budget) has already stopped it. A switch stops the check once
the switch starts changing an upstream. Whoever comes while a stopped check is still
finishing (a chat request, a switch, another `DELETE`) waits for it too. The check itself
is never queued:

| When | Refusal |
|---|---|
| Another check is running, or a stopped one is still finishing | 409 `upstream_trial_in_progress` |
| A chat reply is being made | 409 `upstream_trial_reply_in_progress` |
| Background work (memory extraction, drift) is running | 409 `upstream_trial_background_busy` |
| A switch is running | 409 `upstream_trial_switch_in_progress` |
| The chat upstream cannot answer yet (`launch.state` is not `external` or `ready`) | 409 `upstream_trial_body_unavailable` |
| The server is shutting down | 409 `upstream_trial_shutting_down` |

Nothing is sent to an upstream for a refused check. Ask again when the reason has passed.

## The listening port

| Route | Purpose |
|---|---|
| `GET /admin/server` | The port personacore is listening on, the port it started from and where that came from, whether it moved to another port and which ports it did not try, the saved port, and the port the next start will use |
| `PUT /admin/server/port` | Save a port for the next start (`{"port": 8090}`), or clear the saved port (`{"port": null}`) |

The port is decided at start, in this order: `PERSONACORE_PORT`, then the saved port,
then `8080`. **Saving does not move the running server**; the saved port is used from
the next start.

**When the saved port or `8080` is taken, personacore moves to the next free port.** The
range is the starting port and the ten above it (stopping at 65535); personacore goes
through it in order and listens on the first port it can open. It does not try the ports
used by the upstream processes it can start (the `gguf` sides of every profile in
`upstreams.json`, whether or not that profile is selected), and that includes the starting
port itself. Skipping a port does not make the range longer: it still ends ten above the
starting port. A port is moved past when opening it fails because it is in use, or because
Windows refuses it (a port inside an excluded range); any other failure stops the start.
If no port in the range can be opened, personacore stops and names the range. The port it
moved to is not saved: the next start begins from the saved port or `8080` again. **A port
set with `PERSONACORE_PORT` is never moved**; if it is taken, personacore stops. With
`PERSONACORE_PORT=0` the operating system chooses, and that is not counted as moving.

When it moves, the startup log has one warning naming the starting port, the port it moved
to, where the starting port came from and the ports it did not try (`requested_port`,
`port`, `port_source` and `skipped_ports`), and `GET /admin/server` reports it (below).
The `bind=` field of the startup line that reports the settings is the starting port;
the actual port is in the warning and in `addr=` on the line that says it has started
listening.

`GET /admin/server` returns:

| Field | Meaning |
|---|---|
| `listening_port` | The port personacore is actually listening on (with `PERSONACORE_PORT=0`, the port the operating system chose) |
| `listening_port_source` | Where the starting port came from: `environment` (`PERSONACORE_PORT`), `saved` or `default` |
| `listening_port_requested` | The starting port, from that source (`0` with `PERSONACORE_PORT=0`). Equal to `listening_port` unless personacore moved or `PERSONACORE_PORT=0` |
| `listening_port_shifted` | `true` when personacore could not use `listening_port_requested` and is listening on another port. `false` with `PERSONACORE_PORT=0` |
| `listening_port_skipped` | The ports it did not try because an upstream process of a profile uses them, up to the port it opened (empty when it did not move) |
| `saved_port` | The saved port, or `null` when none is saved, the file cannot be read, or ports cannot be saved in this run |
| `saved_port_unreadable` | `true` when the saved port file exists but cannot be read (not a single number from 1024 to 65535, or it cannot be opened); `false` when there is no file, the file is empty, or ports cannot be saved in this run. Use it to tell "nothing saved" from "a broken file is there" |
| `next_port` | The port the next start will use, worked out now from this process's `PERSONACORE_PORT` and the saved port (`null` if `PERSONACORE_PORT` cannot be read as a port, in which case the next start stops) |
| `next_port_source` | Where `next_port` comes from (same values as `listening_port_source`) |
| `editable` | Whether a port can be saved in this run |

`PUT /admin/server/port` takes `{"port": <number or null>}`; `port` cannot be omitted.
A saved port must be from 1024 to 65535; `0` (let the operating system choose) can only
be given through `PERSONACORE_PORT`. The response has the same fields as
`GET /admin/server`, plus `saved_port_in_use`: whether another program on this machine
is using the saved port on `127.0.0.1` right now (`false` for the port this personacore
is listening on, `null` after clearing). It is worked out by trying to open the port, so
it is also `true` for a port inside a range Windows has excluded (opening it is refused
with a permission error), since the next start cannot listen there either. A port in use
is still saved.

| Status | When |
|---|---|
| 200 | Saved or cleared |
| 400 `invalid_body` | The body cannot be read, `port` is missing, or `port` is not an integer (including an integer too large for a signed 64-bit integer) |
| 400 `invalid_listening_port` | `port` is outside 1024 to 65535 |
| 409 `listening_port_read_only` | Ports cannot be saved in this run (`editable` is `false`) |
| 500 `listening_port_write_failed` | The file could not be written or removed; what was saved before is kept |

The saved port lives in `listening-port.txt` next to `upstreams.json` (see
[Running personacore without the UI](#running-personacore-without-the-ui)). Like the
remembered profile name, it is read and written **only when the profiles live in the
default place**: with `PERSONACORE_UPSTREAMS` set, the file is not read and saving
answers 409. A file that cannot be read (not a single number from 1024 to 65535) is
reported once in the startup log and ignored; it is not deleted. While it stays broken,
`GET /admin/server` says `saved_port_unreadable: true`; saving a port replaces the file,
and clearing removes it. When `PERSONACORE_PORT` is set, it wins over the saved port, and
`next_port_source` says `environment`.

## Errors

Errors from the API (every route under `/v1/*` and `/admin/*`, `/openapi.json`, and
unknown paths under `/v1` and `/admin`) use the OpenAI error shape:

```json
{"error": {"message": "...", "type": "invalid_request_error", "code": "..."}}
```

- `error.message` is a human-readable **Japanese** sentence. Do not parse it.
- Branch on the HTTP status and on `error.code` (present on most errors).
- Error bodies never contain internal paths or stack traces; details go to the server log.
- Saving an upstream profile can also answer 422 with a body that says which field of
  the profile is wrong; its shape is in the OpenAPI document.
- Any path, UI paths included, can answer 403 with `error.code`
  `request_origin_not_allowed` in this shape when the `Host` or `Origin` header is not
  personacore's own (see [Host and Origin checks](#host-and-origin-checks)). The OpenAPI
  document covers it with each route's `default` response.

Treat a status code you do not know as belonging to its class (4xx or 5xx). `error.code`
is an open set: treat a code you do not know as a failure of that status. A later version
may also split the code of an existing condition into a finer one; the list of changes in
[Versioning and compatibility](#versioning-and-compatibility) names the code it replaces.

Responses outside the API do not use this shape: for example a 404 for `/` with
`--no-ui`, or for a missing UI file, has an empty body. They still carry the version
header.

## Versioning and compatibility

The current API version is `1.17`.

The API version is kept separately from the application version and is stated in the
OpenAPI document (`info.version`) and in the `X-Personacore-Api-Version` header. The
paths themselves carry no version: moving to a new API version does not put a version
segment (such as `v1`) into the paths under `/admin`.

### Compatibility policy

| Change | Version |
|---|---|
| Adding a response field, adding an **optional request field**, adding a route | `1.x` (minor) |
| **Adding a value to a response `enum`** | `1.x` (minor). **Clients must accept values they do not know** |
| Widening what a request accepts (adding an `enum` value, raising a length limit, and so on) | `1.x` (minor) |
| Removing, renaming or changing the meaning of a field | `2.0` (major). **The old form is kept for one release** |
| **Adding a required request field, or making an optional field required** | `2.0` (major): every request from an older client would fail with 400 |
| **Narrowing what a request accepts** (removing an `enum` value, lowering a length limit, rejecting a form that used to be accepted, and so on) | `2.0` (major) |
| **Changing an existing status code** (a success from 200 to 201, a failure from 404 to 409, and so on) | `2.0` (major): clients branch on status codes |
| **Adding a new failure status** (returning 409 for a condition that could not occur before, and so on), or adding a value to `error.code` in error bodies | `1.x` (minor). **Clients must treat an unknown status code as its class (4xx / 5xx).** However, making a request that used to succeed fail narrows what is accepted, so that is `2.0` |
| **Splitting the `error.code` of an existing condition into a finer one** (the status code and `type` stay the same) | `1.x` (minor). `error.code` is an open set, and clients must treat a code they do not know as a failure of its status. The changes for that version name the code it replaces |

- **A response `enum` lists "the values that can be returned today"; it is not a closed
  promise.** The document puts `enum` on fields whose spelling is a closed set, so a
  client that validates strictly would see a new value as a breaking change. It is still
  a minor change: if every new state spelling bumped the major version, the version would
  stop meaning anything. Clients are expected to treat an unknown value as an unknown
  state.
- **On the request side the line is "does every request that used to succeed still
  succeed?"** Adding an optional field or an `enum` value is `1.x` (older clients simply
  do not send it). **Adding a required field or narrowing the accepted range makes
  requests that used to succeed fail with 400**, so it is major.
- **Exception: closing, for security, a way of reaching the API that this guide never
  promised does not change the version.** Requests made as this guide describes keep
  working; requests that reached personacore some other way (for example through another
  host name) may start to be refused within `1.x`. The `Host` / `Origin` checks were added
  this way.

Changes in `1.17` (from `1.16`): new routes `POST`, `GET` and `DELETE /admin/upstream/trial`
that run, report and stop a short check of the selected upstreams (see
[A short check of the upstreams](#a-short-check-of-the-upstreams)). The new refusals are
409 `upstream_trial_in_progress`, `upstream_trial_reply_in_progress`,
`upstream_trial_background_busy`, `upstream_trial_switch_in_progress`,
`upstream_trial_body_unavailable` and `upstream_trial_shutting_down`. Chat requests are refused for no new reason: a chat
request stops a running check. No other route changed.

Changes in `1.16` (from `1.15`): a new mark kind, `empty_reply` (last in the list; see
[Marks on replies](#marks-on-replies)), and a new field, `empty_retries`, in each reply's
`origin` (see [Conversation history](#conversation-history)). It is `null` for replies written
before this version; `origin.version` stays `1`. No other field changed.

Changes in `1.15` (from `1.14`): a new route,
`POST /admin/characters/{handle}/sessions/{session_id}/marks`, that puts a mark on a reply or
takes it off, and a new field, `marks`, on each message in
`GET /admin/characters/{handle}/sessions/{session_id}/messages` (see
[Marks on replies](#marks-on-replies)). The new refusals are 404 `message_not_found` and
400 `message_not_a_reply` / `mark_kind_unknown`. Marks do not change what is sent to the
upstream. No other field changed.

Changes in `1.14` (from `1.13`): each message in
`GET /admin/characters/{handle}/sessions/{session_id}/messages` has a new field, `origin`,
that says what produced a reply (see [Conversation history](#conversation-history)). It is
`null` for the user's messages and for replies written before this version. No other
field changed.

Changes in `1.13` (from `1.12`): a new route, `POST /admin/characters/{handle}/copies`, that
creates a new character from a character's settings (see
[Copying a character](#copying-a-character)). Its request takes `handle` and an optional
`display_name`, and its response is the same as creating a character (201). It returns only
errors that already existed. No other route changed.

Changes in `1.12` (from `1.11`): `sampling` on the chat side (`main`) of a profile, in the
profile list, in the response to a save and in a save request, can hold a new optional key,
`end_token_bias` (`{"token": …, "bias": …}`; see
[Upstream inference servers](#upstream-inference-servers)). No `key` or `reason` value was added: a value that
is not usable is refused with the existing `sampling_unusable`, `unknown_sampling_key` and
`main_face_only`. `sampling` is still replaced as a whole when a save sends it, so a client
written for `1.11` that sends `sampling` removes an `end_token_bias` written by hand; read the
profile list and send the whole object back. Chat requests are unchanged.

Changes in `1.11` (from `1.10`): a character has a new field, `response_length` (an object
`{"min": …, "max": …}` or `null`), in responses, and `POST /admin/characters` and
`PATCH /admin/characters/{handle}` accept it as an optional field (see
[Response length target](#response-length-target)). Leaving it out of a `PATCH` keeps the
current value, and leaving it out of a `POST` creates the character with no target. `invalid_columns` of an unreadable character can name the new values
`response_length_min` and `response_length_max`, and a value out of range is refused with
400 and the new `error.code` values `response_length_too_small`, `response_length_too_large`
and `response_length_inverted`.

Changes in `1.10` (from `1.9`): no route, field or `enum` value was added or removed.
A streamed reply that runs away is now cut by personacore: the stream ends with
`finish_reason` `length` and `data: [DONE]`, and the turn is stored with the reply as sent
up to that point (see
[Chat: the OpenAI-compatible endpoint](#chat-the-openai-compatible-endpoint)). So the reply
text of such a stream is no longer all that the model produced: it ends where it was cut.
This also changes the earlier rule that a streamed turn is stored only when the upstream
finished normally; a stream that ends with `length` and `data: [DONE]` is still stored, as
it was when the upstream's own token limit cut it, and a stream the client stopped or the
upstream broke is still not stored. In
`GET /admin/characters/{handle}/sessions/{session_id}/messages`, the `dialogue` and
`narration` of replies written from now on have each runaway stretch folded down to one
copy of its unit; `raw_content` is still the reply as received.

Changes in `1.9` (from `1.8`): each side in the profile list (and in the response to a
save) has two new fields, `sampling` (an object with only the keys written, or `null`) and
`response_tokens` (an integer or `null`), and a save request accepts the same two fields as
optional fields (see [Upstream inference servers](#upstream-inference-servers)). Leaving them
out keeps what is written, as before, so a client written for `1.8` does not remove values
written by hand. Because a save can now send these values, the 422
`upstream_profile_invalid` of a save can name the `key` values `sampling` and
`response_tokens` and the `reason` values `sampling_unusable`, `unknown_sampling_key`,
`response_tokens_unusable` and `main_face_only`, all of which were already in the `enum`
(the notes for `1.7` and `1.8` below said a save did not report them; that is no longer so).

Changes in `1.8` (from `1.7`): a new key `response_tokens` on the chat side of an upstream
profile, and `reasoning_effort` inside its `sampling` (see
[Upstream inference servers](#upstream-inference-servers)). A problem in the profile list
(`ProblemView`) can name the `key` value `response_tokens` and the `reason` values
`response_tokens_unusable` and `main_face_only`. The specification adds these values to the
`enum` of both `ProblemView` and `ProfileInvalidDetail`, but a save does not report them:
a save copies the value already written in the file, and a file whose value is not valid is
refused with 422 `upstream_profiles_unreadable`. A save that makes `context_tokens` not
larger than the side's `response_tokens` is refused with reason `context_tokens_unusable`,
as before. The profile list and the save request did not change. With `response_tokens`
written on the chat side, the cap on a chat request's `max_tokens` is that value instead of
1024; a profile without it behaves as before.

Changes in `1.7` (from `1.6`): a new key `sampling` on each side of an upstream profile
(see [Upstream inference servers](#upstream-inference-servers)). A problem in the profile
list (`ProblemView`) can name the `key` value `sampling` and the `reason` values
`sampling_unusable` and `unknown_sampling_key`. The specification adds these values to the
`enum` of both `ProblemView` and `ProfileInvalidDetail`, but a save does not report them:
a save copies the value already written in the file, and a file whose `sampling` is not
valid is refused with 422 `upstream_profiles_unreadable`, not `upstream_profile_invalid`.
The profile list and the save request did not change: the list does not show the value,
a save request that sends `sampling` is refused with 400, and a save keeps the value
already written for that profile and side.

Changes in `1.6` (from `1.5`): in `GET /admin/server` and the save response of
`PUT /admin/server/port`, the fields `listening_port_requested`, `listening_port_shifted`
and `listening_port_skipped` (see [The listening port](#the-listening-port)). When the
saved port or `8080` is taken, personacore now moves to the next free port instead of
stopping; `listening_port_source` now names where the starting port came from. A port
set with `PERSONACORE_PORT` behaves as before. No route or failure was added or removed.
Version `1.5` was not in any release.

Changes in `1.5` (from `1.4`): the two listening port routes, `GET /admin/server` and
`PUT /admin/server/port` (see [The listening port](#the-listening-port)), with the fields
`listening_port`, `listening_port_source`, `saved_port`, `saved_port_unreadable`,
`next_port`, `next_port_source` and `editable` (the save response adds
`saved_port_in_use`), and their new failures: 400 `invalid_listening_port`, 409
`listening_port_read_only` and 500 `listening_port_write_failed`. No existing route
changed.

Changes in `1.4` (from `1.3`): on the upstream routes (see
[Upstream inference servers](#upstream-inference-servers)), the new route
`POST /admin/upstream/check`; in `GET /admin/upstream` and the routes that return the
same body, the `selected_profile` field, the `unauthorized`, `key_over_plain_http`,
`checked_at` and `check_result` fields of each side, and the `not_started` value of
`launch.state`; in the upstream profiles, the `context_tokens`, `api_key_set`,
`api_key_hint` and `allow_key_over_plain_http` fields of each side, the optional
`context_tokens`, `api_key` and `allow_key_over_plain_http` request fields, and new `key`
and `reason` values in profile problems and in 422 `upstream_profile_invalid`; and two new
chat failures, 502 `upstream_unauthorized` (previously `upstream_failed`) and 502
`upstream_key_not_approved`. A remembered profile is no longer started at launch
(`not_started`); until it is started, chat answers 503 `upstream_unavailable`, as while a
model is loading. The `endpoint` of each side no longer carries a query string or a
fragment (user information was already shown as `***@`), and an endpoint that cannot be
read as a URL with a host is shown as `<読めない宛先>` ("unreadable endpoint"). In
`GET /admin/characters/{handle}/sessions/{session_id}/messages`, the `dialogue` and
`narration` of replies written from now on no longer include thinking that the upstream
leaked into the reply; `raw_content` is still the reply as received. Nothing was removed
or renamed.
Releases v0.3.0 and v0.3.1 still said `1.3` although they already carried these changes
(v0.3.0 part of them, v0.3.1 all of them).

Changes in `1.3` (from `1.2`): the two proposal routes (adoption and rejection; see
[Promises and rules](#promises-and-rules)), the `proposed` and `rejected` values of an
agreement's `state` (proposals are written in the background after each chat turn), and
the new failure 409 `agreement_not_proposed`. The message of `agreement_not_active` now
also covers proposed and rejected ones; its code and status did not change. No existing
route changed shape.

Changes in `1.2` (from `1.1`): the four promise and rule routes (see
[Promises and rules](#promises-and-rules)), the list's `last_turn` field, and their new failures: 409
`agreement_limit_reached` and `agreement_not_active`, 404 `agreement_not_found`, and 400
for an invalid `content` or an unknown `kind`, `keeper` or ending `state`. No existing
route changed.

Changes in `1.1` (from `1.0`): the optional `archived` request field and the
`archived_at` response field on characters, 409 `model_archived` for chat with an
archived character, and `DELETE /admin/characters/{handle}` accepting archived
characters that have conversations.

### Stability per route

| Routes | Promise |
|---|---|
| `/v1/chat/completions`, `/v1/models` | Stable as OpenAI-compatible routes (they follow the OpenAI-compatible shape; adding personacore-specific fields follows the table above) |
| `/admin/*`, `/openapi.json` | Stable within the version (the table above) |
| Routes marked `x-personacore-stability: experimental` in the OpenAPI document (currently only `/admin/characters/{handle}/axis-candidates`) | **Outside the compatibility promise.** Their shape may change without a version change |

## Walkthrough with curl

The examples assume a POSIX shell (Git Bash, WSL, macOS, Linux) and a server started
with `--no-ui`. Set the port first; the rest of the commands only use `$BASE`.

```sh
PORT=8080
BASE="http://127.0.0.1:$PORT"
```

**Fetch the OpenAPI document** (and see the version header):

```sh
curl -s -D - -o openapi.json "$BASE/openapi.json"
```

**Create a character:**

```sh
curl -s -X POST "$BASE/admin/characters" \
  -H 'Content-Type: application/json' \
  -d '{"handle": "aoi", "display_name": "Aoi", "base_persona": "A cheerful university student who loves astronomy."}'
```

**List characters:**

```sh
curl -s "$BASE/admin/characters"
```

**Give the character some personality stats and turn drift on for it:**

```sh
curl -s -X PUT "$BASE/admin/characters/aoi/stats" \
  -H 'Content-Type: application/json' \
  -d '{"stats": [{"axis": "Kindness", "value": 7}, {"axis": "Curiosity", "value": 5}]}'

curl -s -X PATCH "$BASE/admin/characters/aoi" \
  -H 'Content-Type: application/json' \
  -d '{"stat_drift_mode": "on"}'
```

**One chat turn, non-streaming** (needs a running upstream; without one it answers 503):

```sh
curl -s "$BASE/v1/chat/completions" \
  -H 'Content-Type: application/json' \
  -d '{"model": "aoi@new", "messages": [{"role": "user", "content": "Hi! What are you reading?"}]}'
```

The `model` of the response is `aoi@<session-id>`. Note the session id.

**List the conversations, then read the messages of one:**

```sh
curl -s "$BASE/admin/characters/aoi/sessions"

SESSION_ID=1   # the id from the chat response or the list above
curl -s "$BASE/admin/characters/aoi/sessions/$SESSION_ID/messages?limit=20"
```

**List the memories** (extraction runs in the background after each turn, so they may
appear a little later):

```sh
curl -s "$BASE/admin/characters/aoi/memories"
```

**Copy the character to start over** (the copy `aoi-v2` gets the settings, stats and
attributes, but not the conversations or memories):

```sh
curl -s -X POST "$BASE/admin/characters/aoi/copies" \
  -H 'Content-Type: application/json' \
  -d '{"handle": "aoi-v2"}'
```

**Archive the character, then delete it for good** (this removes its conversations and
memories too, and cannot be undone):

```sh
curl -s -X PATCH "$BASE/admin/characters/aoi" \
  -H 'Content-Type: application/json' \
  -d '{"archived": true}'

curl -s -X DELETE "$BASE/admin/characters/aoi"
```

## Known limitations

- **The prompt personacore writes is in Japanese**, and the split of replies into
  dialogue and narration recognises Japanese corner brackets (「」) as dialogue. With
  other languages the reply is still returned unchanged, but the stored split will
  usually put everything in narration.
- Error messages are in Japanese (branch on `error.code`).
- Only Windows has been run. The macOS and Linux data directories above are what the
  code does, not something that has been tried.
- Tool calls, multi-part (image) user content and `n > 1` are not supported.
- **There is no authentication.** The `Host` and `Origin` checks keep out web pages,
  but any program on the same machine, including one run by another user account, can
  call every route (see [Security model](#security-model-local-only-no-authentication)).
- Some lists are bounded and have no paging: the list of conversations, superseded
  memories, attribute revisions and the history of promises and rules return only the
  most recent entries (with a total count). Older entries cannot be read through the API.
