type:: tool

- A WireGuard-based private network. When the `MBX_REMOTE_CACHE` repository variable is `true`, CI joins the maintainer's tailnet, as an ephemeral node tagged `tag:ci`, with `tailscale/github-action` (in the setup action) so that [[mbx]] can reach its shared build cache. It is off by default: see [[mbx]] for why. Authentication is an OAuth client, from the `TS_OAUTH_CLIENT_ID` and `TS_OAUTH_SECRET` repository secrets.
