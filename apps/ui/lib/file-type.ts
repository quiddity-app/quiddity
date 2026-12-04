/** Image types a browser draws without running anything in them. SVG is left
 * out: opened as a page it can carry script. */
const SAFE_IMAGES = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
  'image/avif',
]);

/**
 * The type a file's bytes are served as. A file's type comes from the graph,
 * which is synced and imported and so can't be trusted: `text/html` would make
 * a page with the app's origin if the WebView opened it rather than saved it.
 * Only a short list of images keeps its type.
 */
export function servedType(mime: string): string {
  const bare = mime.replace(/;.*/s, '').trim().toLowerCase();
  return SAFE_IMAGES.has(bare) ? bare : 'application/octet-stream';
}
