type:: tool

- A WireGuard-based private network. CI joins the maintainer's tailnet, as an ephemeral node tagged `tag:ci`, with `tailscale/github-action` (in the setup action) so that [[mbx]] can reach its shared build cache. Authentication is an OAuth client, from the `TS_OAUTH_CLIENT_ID` and `TS_OAUTH_SECRET` repository secrets.
