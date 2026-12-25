alias:: text format

- A graph exports to a directory of Markdown that is readable on its own and imports again with nothing lost. It can also import a [[Logseq]] graph.
- From the command line, with [[quiddity-node]]
	- `quiddity-node -g ~/graph export ~/export` writes the graph to `~/export`, and says how many files it wrote to `assets/`. A file the graph names but this device doesn't have yet is counted as not on this device, and left out.
	- `quiddity-node -g ~/graph import ~/export` reads a directory into the graph. A blank replica can't import: it has to join by syncing first. [[Sync]]
	- `quiddity-node serve --export ~/export` exports the *running* graph, files included, when the process gets SIGUSR1 (`kill -USR1 <pid>`), replacing `~/export`. It is written beside it as `~/export.new`, the old export is moved aside to `~/export.old`, the new one moved in and the old one deleted, so a reader never sees a half-written export and a complete one is on disk throughout: if the node is stopped between the two moves, the next export puts `~/export.old` back first. It refuses a `~/export` that has files in it but no `quiddity.json`, so a mistyped directory is not emptied. The export is done when the node prints `exported N entities to …`; the signal itself says nothing, so a hook should wait for that line before the backup proceeds. `~/export` holds the previous export until the swap, so its being there says nothing about the new one. Unix only.
	- The app has no export or import of its own yet.
- The directory
	- ```
	  export/
	    quiddity.json        marks a Quiddity export, and says which graph and entities it is of
	    quiddity.toml        the graph's settings, if any are set
	    entities/
	      Jane.md
	      Jane 2.md          same name, different entity: only the file name differs
	    journals/
	      2026-10-25.md
	    assets/
	      ea8f163d…200f.png  a file, named for the BLAKE3 hash of its bytes
	  ```
	- `quiddity.json` holds the format's version, the graph's ID, and the ID of the entity in each file. The IDs are how an import into the same graph knows what is there already. They are kept out of the pages: an entity has no ID in its text, and an export writes nothing into the graph. None of them is secret. [[Identity]]
	- [[Binaries]] go in `assets/` as `<hash>.<extension>`, one file for each hash. The extension is the file name's own if it has a short plain one, otherwise the type's, otherwise `bin`; it is for file managers and browsers, and the hash is what identifies the file. So a text export can refer to a file by its path, and a tool that reads Markdown can follow it. The block that holds the file says what it is in its `##blob` line, which is in its Markdown like anything else. [[Add a file]]
	- An export that fails part way removes what it wrote, and the directory too if it made it, so the same command can be run again: it refuses a directory that isn't empty. `quiddity-node export` writes the files of [[Binaries]] after the entities, and a failure there takes out the entities too: an export without its files would pass for a whole one. A directory it refused, because it wasn't empty, is never touched.
- A file is one [[Entity]], as an outline in the style of Logseq's original format.
	- Reading tolerates what other tools do to a file: a leading byte-order mark is dropped, and a file whose every line break is `\r\n` (git's `autocrlf`, a Windows editor) is read as if it had `\n`. Quiddity writes only `\n`, so that is unambiguous; a `\r` among bare `\n`s is still a block's own text. The writer adds a leading blank line to the one file that would otherwise look like CRLF.
	- ```markdown
	  title:: Jane
	  type:: person
	  born:: 1970-01-01

	  - Met at [[Platform Summit#event]] #done
	    a second line of the same block
	  	- A child block, with a ((0198f0c4-…)) reference
	  - Quotable
	    ##id(0198f0c4-…)
	  ```
	- The lines before the first bullet are the entity's name, as `title::`, followed by its properties block. So names needn't be valid or unique file names. Entities whose names match ignoring case and Unicode form ([[Unicode normalisation]]) get numbered file names. The numbering follows the entities' IDs, which never change and, on one device, are in creation order, so the oldest `Jane` is `Jane.md` and moving entities about doesn't swap the files of one export for the next. Deleting an older one still renumbers the rest, and so does an entity made on another device with a lower ID. A name longer than 120 characters or 200 bytes is cut, on a character, to leave room for a number and `.md` within the 255 bytes file systems allow; the full name is in `title::`. A name Windows would read as a device (`con`, `NUL.txt`, `COM1`) gets an underscore after the device part (`con_.txt`). On Windows, which can't write a path of more than 259 UTF-16 units without long-path support, names are cut further to fit that after the export directory, `entities\` and a number; elsewhere the names don't depend on where the export is. [[title]]
	- A properties block that has children, blank lines at either end of its text, or a line that reads as a bullet (`- …`) is written as the first bullet instead: the header is trimmed of blank lines when read, and ends at the first bullet.
	- Child bullets are indented with one tab per level. Continuation lines get the bullet's tabs and two spaces.
	- A block's own properties are part of its text, so they need no special handling.
- Importing
	- With `quiddity.json` present, indentation is read strictly, and the round trip is exact. It is tested that way.
	- Without it, as for a Logseq graph or these pages, indentation is judged by width, fenced code is respected, and `logseq/` and hidden directories are skipped.
	- Symbolic links are never followed, to files or to directories, so importing someone else's directory can't read files outside it. That includes `assets/` and `quiddity.json` being links. `quiddity-node import` ends by naming each one it left, and each file in `assets/` that it didn't keep.
	- A `quiddity.toml` at the top sets the graph's settings, with or without `quiddity.json`. [[Graph settings]]
	- Files in `assets/` are kept if they are named for the hash of what is in them, with any extension or none. In a Logseq graph, so are those that a page links to, and the links are changed to show them. [[Logseq]] Others are left alone and named: a file that doesn't match its name is damaged or not ours. Importing them again changes nothing.
	- Files in `journals/` named `2026-10-25.md` or `2026_10_25.md` become journals. [[Journal]]
	- In a Logseq graph, a link to a day written as Logseq writes it (`[[10th November 2026]]`) finds that day's journal, which is given the alias, and made if there was no file for it. [[Logseq]]
	- A file with no `title::` is named for the file. In a Logseq graph, `___` in the file name is a `/`, `%XX` is the character it encodes (`What%3F` is `What?`), and a name with a `/` is a namespace: the page gets a `parent` to the page above it. [[Logseq]]
	- **An entity the graph already has isn't made again**, when what is imported is Quiddity's own export. So importing one into the graph it came from brings back what has gone and leaves the rest. [[Restoring a backup]]
		- In that graph, the IDs in `quiddity.json` say which entity each file is, whatever it is called now. If the entity has changed since, or is in the [[Trash]], the file is left out and named: the graph's own is never replaced.
		- In any other graph, or with an export from before the IDs were written, a file is skipped if some entity is the same to the letter, one entity for each file. One that differs is imported, and makes a second with the same name.
		- An entity that was deleted for good comes back as a new one, with an ID the export doesn't know. Importing again skips it only until it is changed.
	- `quiddity-node import --dry-run` says what would be added and what would be left, and changes nothing.
	- A [[Logseq]] graph is imported whole each time: twice makes two of everything except journals, which merge. Exports leave out copies that have been merged. [[Duplicates]]
