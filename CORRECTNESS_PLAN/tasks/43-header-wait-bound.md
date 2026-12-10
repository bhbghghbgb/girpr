# 43 — Bound the wait for response headers

- **Source:** follow-up triage promotion (merged follow-ups on the
  response-header wait and the stamp-collection wait sharing the surface).
- **Goal:** a server that accepts the connection but never sends response
  headers cannot hold a worker/budget slot indefinitely; the header wait
  carries the same idle bound as streamed bodies.
- **Validate first:** confirm the product client sets only a connect timeout
  today, so `send()` can wait unbounded on a headerless response; check
  every product fetch path that awaits response headers (hyp JSON, sophon
  manifest/chunk, persistent manifest/hotfix, dispatcher transport) and the
  stamp collection wait.
- **Planned changes:** wrap each header wait in the existing idle deadline
  used for streamed bodies, classified with that path's existing
  transport/timeout arm (retryable where body timeouts already are). Keep
  connect-timeout and body idle/total behaviour unchanged.
- **Tests:** loopback server that accepts and stalls headers: attempt ends
  at the bound with the path's transport classification; steady/slow-header
  success path unchanged.
- **Out of scope:** TLS handshake timing beyond the existing connect
  timeout; capture-tool transport unless the same unbounded wait is proven
  reachable there.
