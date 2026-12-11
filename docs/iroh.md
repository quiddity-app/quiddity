type:: library

- Peer-to-peer QUIC connections between devices identified by public keys, with hole punching and relays. https://iroh.computer
- [[quiddity-node]] runs [[Sync]] over it, and [[Presence]] relies on its keepalives to notice a device that has gone.
- [[iroh-mdns-address-lookup]] finds devices on the same network.
- [[iroh-blobs]], its content-addressed transfer of files by BLAKE3 hash, is what [[Binaries]] use.
