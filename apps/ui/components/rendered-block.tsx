'use client';

import { createElement, memo, useMemo, type ReactNode } from 'react';

import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import Link from 'next/link';

import { BlobFile } from './blob-file';
import {
  BlockRefLink,
  LinkOrNot,
  PropertyChip,
  PropertyLine,
} from './property-chip';
import { textLinkClass } from './ui';

import type { Block, Property, ResolvedLink } from '@/lib/model';

import { appPage, appPageTitle } from '@/lib/nav';
import { useLinkHint } from '@/lib/link-hint';
import { isExternal, openExternal } from '@/lib/open-external';
import { PROP_CLOSE, PROP_OPEN, remarkQuiddity } from '@/lib/remark-quiddity';

/**
 * A block's text split for display: line properties come out, to be drawn as
 * chips; inline ones are swapped for placeholders the Markdown renderer hands
 * back as elements; the rest is Markdown.
 */
export function splitBlock(block: Pick<Block, 'text' | 'properties'>) {
  const inlineProps = block.properties.filter((p) => p.inline);
  const lineProps = block.properties.filter((p) => !p.inline);
  let prose = block.text;
  // From the end, so the offsets of those not yet replaced stay right.
  for (const p of [...block.properties].sort((a, b) => b.start - a.start)) {
    if (p.inline) {
      const placeholder = `${PROP_OPEN}${inlineProps.indexOf(p)}${PROP_CLOSE}`;
      prose = prose.slice(0, p.start) + placeholder + prose.slice(p.end);
    } else {
      const eol = prose[p.end] === '\n' ? 1 : 0;
      prose = prose.slice(0, p.start) + prose.slice(p.end + eol);
    }
  }
  return { prose, lineProps, inlineProps };
}

/** A link out of the app: its URL shows in the corner toast, as in a browser. */
function ExternalLink({
  href,
  children,
}: Readonly<{ href: string; children?: ReactNode }>) {
  const hint = useLinkHint(() => href);
  return (
    <a
      href={href}
      rel="noopener noreferrer"
      className={textLinkClass}
      {...hint}
      onClick={(e) => {
        e.preventDefault();
        void openExternal(href);
      }}
    >
      {children}
    </a>
  );
}

/** A link to a page of the app, which the corner toast names as the sidebar does. */
function AppLink({
  page,
  children,
}: Readonly<{ page: string; children?: ReactNode }>) {
  const hint = useLinkHint(() => appPageTitle(page) ?? page);
  return (
    <Link href={page} className={textLinkClass} {...hint}>
      {children}
    </Link>
  );
}

const code = 'rounded bg-surface-hover px-1 py-0.5 font-mono text-[0.9em]';
// Not `ink-muted`: a block of properties has a ground of its own.
const muted = 'text-ink-secondary';

/** An element of this tag with these classes, for the renderer to use. */
const styled = (tag: string, className: string) =>
  function Styled({ children }: Readonly<{ children?: ReactNode }>) {
    return createElement(tag, { className }, children);
  };

function components(
  links: Record<string, ResolvedLink>,
  inline: Property[],
): Components {
  const map = {
    p: styled('p', 'whitespace-pre-line break-words'),
    h1: styled('h1', 'text-[1.25em] font-semibold'),
    h2: styled('h2', 'text-[1.125em] font-semibold'),
    h3: styled('h3', 'text-[1em] font-semibold'),
    h4: styled('h4', 'font-semibold'),
    h5: styled('h5', 'font-semibold'),
    h6: styled('h6', 'font-semibold'),
    ul: styled('ul', 'list-disc pl-5'),
    // A numbered item draws its own number, so that it starts where it does in
    // the editor and is never wider than the room for it.
    ol: styled('ol', 'list-none'),
    // A task's checkbox is its marker.
    li: ({
      className,
      children,
      'data-marker': marker,
    }: Readonly<{
      className?: string;
      children?: ReactNode;
      'data-marker'?: string;
    }>) =>
      marker === undefined ? (
        <li
          className={
            className?.includes('task-list-item') ? 'list-none' : undefined
          }
        >
          {children}
        </li>
      ) : (
        <li className="flex items-baseline">
          <span className="shrink-0 whitespace-pre">{`${marker} `}</span>
          <div className="min-w-0 flex-1">{children}</div>
        </li>
      ),
    blockquote: styled(
      'blockquote',
      'border-l-2 border-control pl-3 text-ink-secondary',
    ),
    hr: styled('hr', 'my-2 border-control'),
    pre: styled('pre', `overflow-x-auto ${code} p-2`),
    table: styled('table', 'border-collapse text-sm'),
    th: styled('th', 'border border-control px-2 py-1'),
    td: styled('td', 'border border-control px-2 py-1'),
    // Inline code only: inside a `pre` the block's own background is enough.
    code: ({
      className,
      children,
    }: Readonly<{ className?: string; children?: ReactNode }>) => (
      <code className={className ?? code}>{children}</code>
    ),
    // A remote image would be a request to whoever wrote it.
    img: ({ alt }: Readonly<{ alt?: string }>) => (
      <span className={muted}>
        [{/* An empty alt text is no name either. */}
        {/* eslint-disable-next-line @typescript-eslint/prefer-nullish-coalescing */}
        {alt || 'image'}]
      </span>
    ),
    a: ({
      href,
      children,
    }: Readonly<{ href?: string; children?: ReactNode }>) => {
      if (isExternal(href)) {
        return <ExternalLink href={href}>{children}</ExternalLink>;
      }
      const page = appPage(href);
      if (page) {
        return <AppLink page={page}>{children}</AppLink>;
      }
      return <span className={muted}>{children}</span>;
    },
    // Elements of our own, made by remarkQuiddity.
    'quiddity-link': ({ name }: Readonly<{ name?: string }>) => (
      <LinkOrNot linkKey={name ?? ''} links={links} />
    ),
    'quiddity-to': ({
      kind,
      to,
      children,
    }: Readonly<{ kind?: string; to?: string; children?: ReactNode }>) =>
      kind === 'block' ? (
        <BlockRefLink id={to ?? ''}>{children}</BlockRefLink>
      ) : (
        <LinkOrNot linkKey={to ?? ''} links={links} label={children} />
      ),
    'quiddity-ref': ({ id }: Readonly<{ id?: string }>) => (
      <span className={muted}>(({id}))</span>
    ),
    'quiddity-prop': ({ index }: Readonly<{ index?: string }>) => {
      const property = inline[Number(index)];
      return property ? (
        <PropertyChip property={property} links={links} />
      ) : null;
    },
  };
  return map;
}

/** A block's text as it reads, not as it is written. */
export const RenderedBlock = memo(function RenderedBlock({
  block,
  links,
}: Readonly<{
  block: Pick<Block, 'text' | 'properties' | 'blob'>;
  links: Record<string, ResolvedLink>;
}>): ReactNode {
  const { prose, lineProps, inlineProps } = useMemo(() => {
    const split = splitBlock(block);
    // A blob's own line is the file, drawn above: not a chip as well. What
    // follows it is the caption.
    if (block.blob) {
      split.lineProps = split.lineProps.filter(
        (p) => !(p.meta && p.key === 'blob'),
      );
    }
    // A block's `##id(…)` line is for `((…))` to find it by, not for reading.
    // One that isn't right (no ID, say) stays, flagged, so it can be fixed.
    split.lineProps = split.lineProps.filter(
      (p) =>
        !(
          p.meta &&
          p.key.trim().toLowerCase() === 'id' &&
          p.flags.length === 0
        ),
    );
    return split;
  }, [block]);
  const map = useMemo(
    () => components(links, inlineProps),
    [links, inlineProps],
  );
  return (
    <>
      {block.blob && <BlobFile blob={block.blob} />}
      {prose.trim() !== '' && (
        <ReactMarkdown
          remarkPlugins={[remarkGfm, remarkQuiddity]}
          components={map}
        >
          {prose}
        </ReactMarkdown>
      )}
      {lineProps.length > 0 && (
        <div className={prose.trim() === '' ? '' : 'mt-1'}>
          {lineProps.map((p) => (
            <PropertyLine key={p.start} property={p} links={links} />
          ))}
        </div>
      )}
    </>
  );
});
