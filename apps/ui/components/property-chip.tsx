'use client';

import { useState, type ReactNode } from 'react';

import Link from 'next/link';
import { useRouter } from 'next/navigation';

import { EntityLink } from './entity-link';
import { useView } from './use-view';
import { textLinkClass } from './ui';

import type { Property, PropertyValue, ResolvedLink } from '@/lib/model';

import { useLinkHint } from '@/lib/link-hint';
import { useGraph } from '@/lib/use-graph';

const unresolved = 'cursor-help underline decoration-dashed underline-offset-2';

/**
 * A link to an entity, as the core resolved it. `fallback` is the name to show
 * if the core has no answer for `linkKey`.
 */
export function LinkOrNot({
  linkKey,
  fallback = linkKey,
  links,
  label,
}: Readonly<{
  linkKey: string;
  fallback?: string;
  links: Record<string, ResolvedLink>;
  /** What to show instead of the link's name, as in `[label]([[Name]])`. */
  label?: ReactNode;
}>) {
  const resolved = links[linkKey];
  const target = resolved ?? { kind: 'missing' };
  const name = label ?? resolved?.name ?? fallback;
  const destination = resolved?.name ?? fallback;
  const qualifiers = resolved?.qualifiers ?? '';
  if (target.kind === 'entity') {
    return (
      <EntityLink
        id={target.id}
        className={textLinkClass}
        title={qualifiers || undefined}
      >
        {name}
      </EntityLink>
    );
  }
  if (target.kind === 'missing') {
    return (
      <NewEntityLink
        name={name}
        destination={destination}
        linkKey={linkKey}
        qualifiers={qualifiers}
      />
    );
  }
  return (
    <AmbiguousLink
      name={name}
      destination={destination}
      linkKey={linkKey}
      qualifiers={qualifiers}
    />
  );
}

/** A link that several entities match, which goes to a page that lists them. */
function AmbiguousLink({
  name,
  destination,
  linkKey,
  qualifiers,
}: Readonly<{
  name: ReactNode;
  destination: string;
  linkKey: string;
  qualifiers: string;
}>) {
  const view = useView();
  const hint = useLinkHint(() => destination);
  return (
    <Link
      {...hint}
      href={view.href({
        path: '/disambiguate/',
        main: null,
        open: view.open,
        search: view.search,
        link: linkKey,
      })}
      className={`text-ink-secondary ${unresolved}`}
      title={
        qualifiers
          ? `Several entities match ${qualifiers}`
          : 'Several entities match'
      }
    >
      {name}
    </Link>
  );
}

/** A link to an entity that doesn't exist yet. Following it makes the entity. */
function NewEntityLink({
  name,
  destination,
  linkKey,
  qualifiers,
}: Readonly<{
  name: ReactNode;
  destination: string;
  linkKey: string;
  qualifiers: string;
}>) {
  const graph = useGraph();
  const view = useView();
  const router = useRouter();
  const hint = useLinkHint(() => destination);
  return (
    <a
      href="#"
      className={textLinkClass}
      title={qualifiers || undefined}
      {...hint}
      onClick={(e) => {
        e.preventDefault();
        const id = graph.followLink(linkKey);
        router.push(e.shiftKey ? view.toSide(id) : view.toMain(id));
      }}
    >
      {name}
    </a>
  );
}

export function Value({
  value,
  links,
}: Readonly<{
  value: PropertyValue;
  links: Record<string, ResolvedLink>;
}>) {
  switch (value.kind) {
    case 'text': {
      return <>{value.text}</>;
    }
    case 'link': {
      return (
        <LinkOrNot linkKey={value.key} fallback={value.name} links={links} />
      );
    }
    case 'ref': {
      return <span className="text-ink-secondary">(({value.id}))</span>;
    }
    case 'parts': {
      return (
        <>
          {value.items.map((item, i) => (
            <Value key={i} value={item} links={links} />
          ))}
        </>
      );
    }
    case 'list': {
      return (
        <>
          {value.items.map((item, i) => (
            <span key={i}>
              {i > 0 && ', '}
              <Value value={item} links={links} />
            </span>
          ))}
        </>
      );
    }
  }
}

/** A link to the entity holding a block, written `[label](((id)))`. */
export function BlockRefLink({
  id,
  children,
}: Readonly<{ id: string; children: ReactNode }>) {
  const graph = useGraph();
  const view = useView();
  const router = useRouter();
  const [missing, setMissing] = useState(false);
  return (
    <button
      type="button"
      className={
        missing
          ? 'text-ink-secondary cursor-help underline decoration-dashed underline-offset-2'
          : textLinkClass
      }
      title={
        missing ? 'No block has this id' : 'Opens the page holding the block'
      }
      onClick={(e) => {
        try {
          const entity = graph.followBlockRef(id);
          router.push(e.shiftKey ? view.toSide(entity) : view.toMain(entity));
        } catch {
          setMissing(true);
        }
      }}
    >
      {children}
    </button>
  );
}

/** A property's key, which goes to the entity that defines the property. */
function PropertyKey({
  property,
  className,
  children,
}: Readonly<{
  property: Property;
  className: string;
  children: ReactNode;
}>) {
  const graph = useGraph();
  const view = useView();
  const router = useRouter();
  if (property.definition !== null) {
    return (
      <EntityLink
        id={property.definition}
        className={`${className} hover:underline`}
      >
        {children}
      </EntityLink>
    );
  }
  // Nobody has made it yet, so following it does: a tag is a link to the
  // entity it names, and a property's key goes to the entity that defines it.
  return (
    <a
      href="#"
      className={`${className} hover:underline`}
      onClick={(e) => {
        e.preventDefault();
        const id = property.inline
          ? graph.followLink(property.key)
          : graph.defineProperty(property.key);
        router.push(e.shiftKey ? view.toSide(id) : view.toMain(id));
      }}
    >
      {children}
    </a>
  );
}

const flaggedChip = 'ring-1 ring-flag-ring';

/**
 * A property written as a line, `key:: value`, drawn as text the way Logseq
 * does: the key in bold with its `::`, a link to the entity that defines it,
 * then the value, whose links are links. A meta-property reads `##key` and its
 * parameter as written. One that doesn't fit its schema is ringed, and says
 * why on hover.
 */
export function PropertyLine({
  property,
  links,
}: Readonly<{
  property: Property;
  links: Record<string, ResolvedLink>;
}>) {
  const flagged = property.flags.length > 0;
  return (
    <div
      className={flagged ? `break-words rounded ${flaggedChip}` : 'break-words'}
      title={flagged ? property.flags.join('\n') : undefined}
      data-flagged={flagged || undefined}
    >
      {property.meta ? (
        <>
          <span className="text-ink-secondary">##{property.key}</span>
          {property.value?.kind === 'text' && (
            <>
              {' '}
              <code>{property.value.text}</code>
            </>
          )}
        </>
      ) : (
        <>
          <PropertyKey property={property} className="font-bold">
            {property.key}::
          </PropertyKey>
          {property.value !== null && (
            <>
              {' '}
              <Value value={property.value} links={links} />
            </>
          )}
        </>
      )}
    </div>
  );
}

/** What follows a chip's opening: its key and value. */
function Body({
  property,
  links,
}: Readonly<{
  property: Property;
  links: Record<string, ResolvedLink>;
}>) {
  // A bare tag is a plain link, drawn by `PropertyChip`.
  if (property.value === null) {
    return null;
  }
  return (
    <>
      <PropertyKey property={property} className="text-ink-secondary">
        {property.key}
      </PropertyKey>
      <span>
        <Value value={property.value} links={links} />
      </span>
    </>
  );
}

/**
 * An inline property. A bare tag is an ordinary link, `#` included in its
 * text. One with a value is a pill: the key, then its value. A
 * meta-property shows `##key` and its parameter as written. One whose
 * property doesn't fit its schema is ringed, and says why on hover.
 */
export function PropertyChip({
  property,
  links,
}: Readonly<{
  property: Property;
  links: Record<string, ResolvedLink>;
}>) {
  const flagged = property.flags.length > 0;
  if (!property.meta && property.value === null) {
    return (
      <span
        className={flagged ? `rounded ${flaggedChip}` : undefined}
        title={flagged ? property.flags.join('\n') : undefined}
        data-flagged={flagged || undefined}
      >
        <PropertyKey property={property} className={textLinkClass}>
          #{property.key}
        </PropertyKey>
      </span>
    );
  }
  return (
    <span
      className={`inline-flex items-baseline gap-1 rounded-full bg-surface-hover px-2 py-0.5 text-xs leading-5 ${flagged ? flaggedChip : ''}`}
      title={flagged ? property.flags.join('\n') : undefined}
      data-flagged={flagged || undefined}
    >
      {property.meta ? (
        <>
          <span className="text-ink-secondary">##{property.key}</span>
          {property.value?.kind === 'text' && (
            <code>{property.value.text}</code>
          )}
        </>
      ) : (
        <Body property={property} links={links} />
      )}
    </span>
  );
}
