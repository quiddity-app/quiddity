/** The types we can handle cleanly and safely: a browser that opens one as a
 * page runs nothing in it with the app's origin. A PDF can carry script, but
 * only its viewer runs that, apart from the page. SVG is left out: opened as a
 * page, its script is the page's. */
const SAFE_TYPES = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
  'image/avif',
  'application/pdf',
]);

/** A MIME type without its parameters, as it is compared. */
const bare = (mime: string) => mime.replace(/;.*/s, '').trim().toLowerCase();

/** Whether a file says it is a PDF, which the page can show. */
export function isPdf(mime: string): boolean {
  return bare(mime) === 'application/pdf';
}

/**
 * The type a file's bytes are served as. A file's type comes from the graph,
 * which is synced and imported and so can't be trusted: `text/html` would make
 * a page with the app's origin if the WebView opened it rather than saved it.
 * Only a type in `SAFE_TYPES` is kept.
 */
export function servedType(mime: string): string {
  const type = bare(mime);
  return SAFE_TYPES.has(type) ? type : 'application/octet-stream';
}
