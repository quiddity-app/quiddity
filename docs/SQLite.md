type:: library
alias:: rusqlite

- An embedded SQL database that keeps a whole database in one file, and is meant as an application file format. https://sqlite.org/appfileformat.html
- [[quiddity-node]] keeps a graph in one SQLite file, through [rusqlite](https://github.com/rusqlite/rusqlite) with SQLite compiled in (`bundled`, and its `blob` feature for reading a file in pieces), so the version and the options are ours.
- Its security advice is for files that come from somewhere else, and a graph may: https://sqlite.org/security.html. Quiddity reads its file as untrusted, and how is in [[Storage]].
