# Providers module rules

- Owns Git-host pull-request discovery and issue-provider adapters, normalized
  into provider DTOs and disposable cache entries.
- Providers hold no authoritative Task state; core writes issue links through
  `store`.
- Offline, unauthorized, rate-limited, and unsupported are typed states, never
  silently "no PR". Multiple matching PRs stay a list.
- Jira links accept only an exact HTTPS browse URL, never fuzzy titles or keys.
- Credentials never reach clients, logs, or caches.
- Verify with `cargo test -p termloop-providers` using recorded or fake
  fixtures.
