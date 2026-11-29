alias:: title bar, document title, tab title

- The title of the window, or of the browser's tab, is the page being shown, then the app: "Loro – Quiddity". The app's name alone stands until there is a page, as on the home redirect.
	- An entity gives its title, and follows a rename as it is made.
	- An app page gives the name the sidebar and the Go menu give it: "All entities", "Graph", "Settings", "About". [[Menus]]
	- The page comes first so that a tab strip, or a task switcher, that cuts the end off still says which page it is.
- On macOS the title bar is drawn over the page, so the page's own ground shows behind the title and the window's buttons, in the theme the page is in.
	- The window is made with `titleBarStyle: "Overlay"` (`tauri.conf.json`; other platforms ignore it). The title is still the system's text, centred in the bar.
	- A webview that covers the window leaves nothing to drag it by, so `TitlebarOverlay` (`components/titlebar-overlay.tsx`) draws a transparent strip the height of the bar with `data-tauri-drag-region`. Dragging and a double click to maximise need `core:window:allow-start-dragging` and `core:window:allow-toggle-maximize` in the capabilities.
	- The top of the shell keeps clear of it by the same inset it keeps clear of a mobile status bar: `--inset-top` is the larger of the safe-area inset and `--titlebar-inset`, which is 28px while the root has `data-titlebar="overlay"`. The component sets that, only in the app on a Mac (`titlebarOverlay` in `lib/titlebar.ts`), so the page is padded a moment after it first paints.
	- Not run on a Mac: this was written on Linux from Tauri's documentation. The 28px is the usual height of a title bar, and may want changing if the buttons sit badly. `e2e/titlebar.spec.ts` tests the decision and the padding, not the window.
- How it works
	- `DocumentTitle` (`components/document-title.tsx`), in the root layout beside the key handlers, reads the view and the main entity's title and sets `document.title`. It draws nothing. [[The UI]]
	- A webview doesn't take the window's title from `document.title`, so in the app it also calls the window's `setTitle` (`lib/window-title.ts`). That needs `core:window:allow-set-title` in the shell's capabilities, which `core:default` doesn't include. [[The shell]]
	- The wording is `windowTitle` in `lib/page-title.ts`.
	- Setting `document.title` once isn't enough: the layout's metadata title is a `<title>` React owns, and it writes "Quiddity" into it after the page hydrates. `keepDocumentTitle` (`lib/window-title.ts`) sets the title and puts it back if anything else changes it, until the title it holds changes.
	- The title the shell opens with, "Quiddity" in `tauri.conf.json`, shows until the UI has loaded.
	- Not run in the app yet: the window call was written from Tauri's documentation. `e2e/document-title.spec.ts` checks `document.title` in a browser only.
