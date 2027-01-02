type:: crate

- iroh's mDNS address lookup, in a crate of its own: devices announce their addresses on the local network and hear those of others, so one can be dialled by ID with no relay or internet.
- [[quiddity-node]] adds it beside the n0 lookups to an endpoint after binding it (`bind`, unless `--local`), so a host with no multicast loses this lookup and not the endpoint, and [[iroh]] tries every lookup at once. [[Sync]]
- [[quiddity-node]] also listens to what it hears, to decide who to dial first: see [[Availability tiers]]. A device heard while iroh is looking that device up goes to the lookup and not to subscribers, so the node wraps the lookup to hear both (`nearby.rs`).
- On Android it needs `CHANGE_WIFI_MULTICAST_STATE` and a multicast lock, held by the connectivity plugin for as long as the endpoint is looking. Android 17 also asks for the user's leave to use the local network, and the app adds the lookup only once it has it. Not run on a device. [[Background]]
