---
name: "SCRATCH-stdlib-network"
description: "Two paired modules, both speaking HTTP, paired by protocol but split by direction so neither name is ambiguous about which side you're on."
tags:
  - "yinz-compiler"
created_at: "2026-05-20"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Standard Library — Network (request + server)

Two paired modules, both speaking HTTP, paired by protocol but split by direction so neither name is ambiguous about which side you're on.

| Module | Direction |
|---|---|
| `request` | Outbound — your program reaches out to other servers |
| `server`  | Inbound — your program serves endpoints for other clients |

Both modules share the `Request` / `Response` types (capital — types per Rule 10), since HTTP messages are direction-agnostic at the wire level. The `request` module BUILDS Requests and CONSUMES Responses; the `server` module CONSUMES Requests and BUILDS Responses.

Early design — the API shape is not locked. What follows is the direction-of-travel, not the committed surface.

---

## `request` — outbound HTTP

All operations use the `errors` system — handle or pass up.

### High-level helpers (tier 1)

```
let response = request.get(`https://api.example.com/users`)
if (response.failed()) {
  log(response.message)
  return
}
let users = response.json()

let response = request.post(`https://api.example.com/users`, {
  body: { name: `Alice`, email: `alice@example.com` },
  headers: { authorization: `Bearer token123` }
})

request.put(url, options)
request.delete(url, options)
request.patch(url, options)
request.websocket(url)
```

### Mid-level builder (tier 2)

For cases the helpers don't cover (custom methods, complex headers, retries, timeouts). Step-by-step on a named variable — no chaining (Golden Rule 9):

```
let req = request.build()
req.method(`PATCH`)
req.url(`https://api.example.com/users/42`)
req.header(`authorization`, `Bearer token`)
req.body({ status: `active` })
req.timeout(duration.seconds(5))
let response = req.send()
```

### Low-level socket access (tier 3)

```
let socket = net.tcp.connect(host, port)
```

Raw socket access. The floor of the user-accessible network stack — anything lower is FFI territory.

---

## `server` — inbound HTTP

Module-level functions on the singleton `server` namespace. Routes register at module scope, then `server.listen()` starts accepting connections.

```
server.route(`GET`, `/users`, listUsers)
server.route(`POST`, `/users`, createUser)
server.route(`GET`, `/users/:id`, getUser)
server.middleware(authCheck)
server.listen(3000)
```

Handler signature:

```
function listUsers(req: Request) -> Response errors {
  let users = loadUsers()
  return Response.json(users)
}
```

---

## Expansion candidates

- WebSocket support beyond the initial `request.websocket(url)` (full bidirectional protocol, framing)
- Middleware composition patterns (ordering, short-circuiting)
- Request/response streaming (chunked transfer, server-sent events)
- File upload handling
- Cookie management (parse/set helpers on both directions)
- CORS configuration on `server`
- HTTPS/TLS certificate configuration
- Rate limiting helpers
- Retry logic with backoff (likely on the `request` builder)
- Multi-server-per-process (if the single-server assumption breaks)

