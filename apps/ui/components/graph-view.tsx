'use client';

import { useEffect, useId, useMemo, useRef, useState } from 'react';

import { useRouter } from 'next/navigation';
import { drag, type D3DragEvent } from 'd3-drag';
import { pointer, select, type Selection } from 'd3-selection';
import 'd3-transition';
import {
  zoom,
  zoomIdentity,
  type ZoomBehavior,
  type ZoomTransform,
} from 'd3-zoom';

import { Region, Skeleton } from './boundary';
import { useView } from './use-view';
import { Button } from './ui';

import type { SimulationLinkDatum, SimulationNodeDatum } from 'd3-force';
import type { Connections } from '@/lib/model';
import type { Frame, Problem } from '@/lib/layout';

import {
  DEFAULT_FORCES,
  FORCE_CONTROLS,
  loadForces,
  HUB_PIN_HELP,
  SLACK_END_HELP,
  saveForces,
  type Forces,
} from '@/lib/graph-forces';
import { fitTransform, largestGroup } from '@/lib/graph-fit';
import {
  LABEL_PX,
  LINK_DEVICE_PX,
  labelFits,
  radius as nodeRadius,
} from '@/lib/graph-style';
import {
  cachedPosition as cachedPositionOf,
  cachedTransform as cachedTransformOf,
  remember,
} from '@/lib/graph-layout';
import {
  filterConnections,
  HIDE_ALL,
  type GraphShow,
} from '@/lib/graph-filter';
import { startLayout } from '@/lib/layout-client';
import { useDeferredRead } from '@/lib/use-graph';

interface Node extends SimulationNodeDatum {
  id: string;
  title: string;
  degree: number;
}

/** A weak link is one a property makes to the entity that defines it. */
type Link = SimulationLinkDatum<Node> & { weak: boolean };

/** How much fainter a weak link is drawn. */
const WEAK_ALPHA = 0.35;
/** How long the highlight takes to fade in or out, so a passing pointer is a glimmer. */
const FADE_MS = 150;
/** How long the pointer rests on a node before it is highlighted from nothing. */
const INTENT_MS = 60;

const radius = (n: Node) => nodeRadius(n.degree);

/**
 * The theme's colours for the graph, read from the page: a canvas can't take a
 * colour from a class, so it asks for the values the stylesheet gives.
 */
const readColours = () => {
  const style = getComputedStyle(document.documentElement);
  const get = (name: string) => style.getPropertyValue(name).trim();
  return {
    link: get('--graph-link'),
    fill: get('--graph-node'),
    stroke: get('--graph-node-stroke'),
    text: get('--graph-label'),
    current: get('--graph-current'),
  };
};

/** How the graph draws itself, kept apart from React. */
interface Drawing {
  /** Gives the drawing the graph, and what of it to show (all, if not said):
   * every entity in `all` is laid out, but only those in `data` are drawn. */
  update(all: Connections, data?: Connections): void;
  /** Runs the layout on these weights. */
  tune(forces: Forces): void;
  /** Frames the main body of the graph. */
  fit(): void;
  /** Picks out one entity as the one the graph is about, or none. */
  highlight(id: string | null): void;
  stop(): void;
}

/** Each entity's neighbours, and (filled in as it goes) how many links each has. */
function neighbourhood(
  edges: Connections['edges'],
  degree: Map<string, number>,
): Map<string, Set<string>> {
  const neighbours = new Map<string, Set<string>>();
  const link = (from: string, to: string) => {
    degree.set(from, (degree.get(from) ?? 0) + 1);
    const set = neighbours.get(from) ?? new Set<string>();
    set.add(to);
    neighbours.set(from, set);
  };
  for (const { source, target } of edges) {
    link(source, target);
    link(target, source);
  }
  return neighbours;
}

/**
 * Gives a place to each entity without one: beside one it links to, if that
 * has a place, or near the middle, so it doesn't fly in from nowhere and shove
 * the rest. Those it places are `unsettled`, free to move until the layout ends.
 * Those `cachedPosition` already knows are left where they were.
 */
function placeNew(
  nodes: Node[],
  neighbours: Map<string, Set<string>>,
  unsettled: Set<string>,
  cachedPosition: (id: string) => unknown,
) {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  for (const n of nodes) {
    if (cachedPosition(n.id)) {
      continue;
    }
    if (n.x === undefined || n.y === undefined) {
      const friend = [...(neighbours.get(n.id) ?? [])]
        .map((id) => byId.get(id))
        .find((f) => f?.x !== undefined && f?.y !== undefined);
      const angle = Math.random() * Math.PI * 2;
      n.x = (friend?.x ?? 0) + Math.cos(angle) * 30;
      n.y = (friend?.y ?? 0) + Math.sin(angle) * 30;
    }
    unsettled.add(n.id);
  }
}

/** What is on screen, in graph space, and how big a pixel is there. */
interface Viewport {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  px: number;
}

/** How many paints in a row must have drawn the same links before a picture of
 * them is made: enough that a pan or a zoom, which asks for a different one
 * every frame, never pays for a picture it won't use. */
const STILL_PAINTS = 2;

/** How far a pan can go, as a fraction of the canvas, before a picture of the
 * links is made again where it has got to. Until then the picture is drawn
 * where the pan has taken it, and only the strip it no longer covers is
 * stroked. */
const PAN_REUSE = 0.25;

/** A node whose radius on screen is under this many pixels is drawn as a speck. */
const SPECK_PX = 1.5;

/**
 * The nodes that pass `wanted`, in two paths: circles, filled and stroked, and
 * those too small on screen to show a circle (the whole graph, when it is
 * zoomed out) as squares of the outline's colour, which costs a fraction of an
 * arc. Nodes off screen are left out.
 */
function circles(
  ctx: CanvasRenderingContext2D,
  nodes: Node[],
  wanted: (n: Node) => boolean,
  port: Viewport,
) {
  const round = new Path2D();
  const specks = new Path2D();
  for (const n of nodes) {
    if (n.x === undefined || !wanted(n)) {
      continue;
    }
    const r = radius(n);
    const y = n.y ?? 0;
    if (
      n.x + r < port.x0 ||
      n.x - r > port.x1 ||
      y + r < port.y0 ||
      y - r > port.y1
    ) {
      continue;
    }
    if (r < SPECK_PX * port.px) {
      specks.rect(n.x - port.px, y - port.px, 2 * port.px, 2 * port.px);
    } else {
      round.moveTo(n.x + r, y);
      round.arc(n.x, y, r, 0, Math.PI * 2);
    }
  }
  ctx.fill(round);
  ctx.stroke(round);
  const fill = ctx.fillStyle;
  ctx.fillStyle = ctx.strokeStyle;
  ctx.fill(specks);
  ctx.fillStyle = fill;
}

/** The links, in one path at one strength, off screen ones left out; how many were drawn. */
function strokeLinks(
  ctx: CanvasRenderingContext2D,
  links: Iterable<Link>,
  alpha: number,
  port: Viewport,
): number {
  let drawn = 0;
  ctx.beginPath();
  for (const l of links) {
    const { source, target } = l as { source: Node; target: Node };
    if (source.x === undefined || target.x === undefined) {
      continue;
    }
    const sy = source.y ?? 0;
    const ty = target.y ?? 0;
    if (
      (source.x < port.x0 && target.x < port.x0) ||
      (source.x > port.x1 && target.x > port.x1) ||
      (sy < port.y0 && ty < port.y0) ||
      (sy > port.y1 && ty > port.y1)
    ) {
      continue;
    }
    drawn++;
    ctx.moveTo(source.x, sy);
    ctx.lineTo(target.x, ty);
  }
  ctx.globalAlpha = alpha;
  ctx.stroke();
  return drawn;
}

/**
 * The nodes with the focus dimmed (to `far` of their strength) except for it
 * and its neighbours, the focus itself ringed more heavily. Lines are a fixed size on screen, so the
 * viewport's `px` is the zoom divided out.
 */
function drawFocused(
  ctx: CanvasRenderingContext2D,
  nodes: Node[],
  focused: string,
  near: ReadonlySet<string>,
  far: number,
  port: Viewport,
) {
  const { px } = port;
  ctx.lineWidth = px;
  ctx.globalAlpha = far;
  circles(ctx, nodes, (n) => n.id !== focused && !near.has(n.id), port);
  ctx.globalAlpha = 1;
  circles(ctx, nodes, (n) => n.id !== focused && near.has(n.id), port);
  const focusNode = nodes.find((n) => n.id === focused);
  if (focusNode?.x !== undefined) {
    ctx.lineWidth = 2 * px;
    ctx.beginPath();
    ctx.arc(focusNode.x, focusNode.y ?? 0, radius(focusNode), 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  }
}

/** Whether a node is near enough to what is on screen for its label to matter. */
function inLabelRange(
  x: number,
  y: number,
  x0: number,
  x1: number,
  y0: number,
  y1: number,
) {
  return x >= x0 - 200 && x <= x1 + 50 && y >= y0 - 50 && y <= y1 + 50;
}

/**
 * Draws on `canvas`, with `list` holding a real link for each entity. The
 * canvas is what is seen, and is much cheaper than an element per node and
 * edge to move on every tick; the links are for keyboards and screen readers
 * and are not positioned, so they cost nothing while the layout runs. Both
 * are owned here rather than by React.
 */
export function draw(
  canvas: HTMLCanvasElement,
  list: HTMLElement,
  open: (id: string, aside: boolean) => void,
  hrefOf: (id: string) => string,
  /**
   * `persist` is whether the layout and view are remembered, and restored. The
   * graph of everything does; a view of part of it must neither read the whole
   * graph's positions nor overwrite them.
   */
  { persist = true }: { persist?: boolean } = {},
): Drawing {
  const cachedPosition = persist ? cachedPositionOf : () => {};
  const cachedTransform = persist ? cachedTransformOf : () => null;
  let current: string | null = null;
  const root = select(canvas);
  const dark = matchMedia('(prefers-color-scheme: dark)');
  let colours = readColours();

  // Every entity and link takes part in the layout, whether or not it is
  // shown: hiding a kind only leaves it out of what is drawn, so the rest
  // doesn't move.
  let nodes: Node[] = [];
  let links: Link[] = [];
  // What is drawn and can be pointed at: the entities and links that pass the
  // view's filter, a subset of the above.
  let shown: Node[] = [];
  let shownLinks: Link[] = [];
  // The shown links by weight, and by the entities they join, so a paint
  // doesn't sort them out again.
  let strong: Link[] = [];
  let loose: Link[] = [];
  let incident = new Map<string, Link[]>();
  let edges: Connections['edges'] = [];
  // What `update` was last given in full, so that a change of filter alone
  // doesn't set the layout going again.
  let lastAll: Connections | null = null;
  let view: ZoomTransform = zoomIdentity;
  // The layout runs off this thread, and reports where everything is: `frame`
  // copies that into the nodes (by index, in the order `update` gave them).
  const layout = startLayout(
    (frame) => {
      onFrame(frame);
    },
    () => {
      // A cold problem sends no frame, so nothing else would say it moved.
      canvas.dataset.layout = 'page';
    },
  );
  // Which problem the layout was last given, and the nodes it was for: a frame
  // for an earlier one has the wrong entities in its places.
  let generation = 0;
  let laidOut: Node[] = [];

  let neighbours = new Map<string, Set<string>>();
  // The entity being highlighted, which stays set while the highlight fades
  // out. `emphasis` is how strongly it shows, from 0 to 1, and moves towards
  // `target` over `FADE_MS`.
  let focused: string | null = null;
  let emphasis = 0;
  let target = 0;
  let lastFrame = 0;
  let dragged: Node | null = null;
  let moved = false;
  let ratio = 1;
  let cssWidth = 0;
  let cssHeight = 0;
  let frame = 0;

  // The links, drawn once into canvases of their own at full strength, for the
  // paints that follow. Stroking thousands of lines is most of what a frame
  // costs when zoomed in, and a hover changes only what is dimmed: the same
  // links in the same places, which a copy of the picture can be drawn at any
  // strength. Strong and weak links are kept apart, as they are dimmed apart
  // (a weak one is fainter again), so that where they cross the picture is
  // the one the strokes would have made. It is made once nothing has moved for
  // a few paints, not at once, so that a pan, a zoom or a layout still running
  // (every paint different) pay nothing extra.
  const layerCanvases = {
    strong: document.createElement('canvas'),
    loose: document.createElement('canvas'),
  };
  let linkLayer: {
    key: string;
    links: Link[];
    /** Where every node was, `x` then `y`, when it was made. */
    at: Float64Array;
    /** Where the view's origin was, which a pan is measured from. */
    x: number;
    y: number;
    drawn: number;
  } | null = null;
  // A canvas that loses its context (the GPU process restarting, say) comes
  // back empty but still sized, so a picture on it would match and draw
  // nothing. So none is made while a layer has no context, and the picture is
  // dropped both when one is lost and when it is restored (a paint in between
  // could have made one on the empty canvas): the links are stroked directly
  // until another is made.
  const lostLayers = new Set<HTMLCanvasElement>();
  for (const layer of Object.values(layerCanvases)) {
    layer.addEventListener('contextlost', () => {
      lostLayers.add(layer);
      linkLayer = null;
    });
    layer.addEventListener('contextrestored', () => {
      lostLayers.delete(layer);
      linkLayer = null;
      // An idle graph would otherwise keep a frame drawn in between.
      repaint();
    });
  }
  let lastKey = '';
  let lastLinks: Link[] = [];
  /** Where every node was in the last paint, `x` then `y`. */
  let seen = new Float64Array(0);
  // How many paints in a row have had the same key and the same places.
  let still = 0;
  /** What the links look like, apart from where their ends are, and so when a
   * picture of them is still true: where the view is, the size and density of
   * the canvas, and their colour. */
  /** Says something to the tests through a `data-` attribute, writing it only
   * if it has changed, as a write that changes nothing still costs a style
   * recalculation. */
  const setData = (name: string, value: string) => {
    if (canvas.dataset[name] !== value) {
      canvas.dataset[name] = value;
    }
  };

  const linkKey = () =>
    [canvas.width, canvas.height, ratio, view.k, colours.link].join(',');
  /** Notes where the nodes are, and says whether any has moved since the last
   * paint. They are compared exactly, node by node (a few thousand numbers,
   * against stroking as many lines), so that every way a node can move is
   * noticed without each having to say so, and no two moves can cancel. */
  const noteMoves = (): boolean => {
    let moved = seen.length !== 2 * nodes.length;
    if (moved) {
      seen = new Float64Array(2 * nodes.length);
    }
    // A counter rather than `entries()`, which makes an array of two for
    // every node on every paint: the trace of a pan had a third of its script
    // time in that iterator's `next`.
    let at = 0;
    for (const n of nodes) {
      const x = n.x ?? 0;
      const y = n.y ?? 0;
      if (seen[at] !== x || seen[at + 1] !== y) {
        moved = true;
        seen[at] = x;
        seen[at + 1] = y;
      }
      at += 2;
    }
    return moved;
  };
  const sizeLike = (layer: HTMLCanvasElement) => {
    // Resizing a canvas is allocating it again, so only when it must be.
    if (layer.width !== canvas.width || layer.height !== canvas.height) {
      layer.width = canvas.width;
      layer.height = canvas.height;
    }
  };

  /** Makes the picture of the links: each sort on a canvas of its own, as
   * they stand now. Says how many were drawn, or null if it couldn't be made
   * (a canvas was lost, or has no context). */
  const buildLinkLayer = (
    ctx: CanvasRenderingContext2D,
    port: Viewport,
  ): number | null => {
    // The weak links' canvas is left alone when there are none, which is
    // how the graph starts: it would be a second canvas of the same size
    // with nothing on it.
    const made = [
      [layerCanvases.strong, strong] as const,
      ...(loose.length > 0 ? [[layerCanvases.loose, loose] as const] : []),
    ];
    const contexts = made.map(([layer]) => {
      sizeLike(layer);
      return layer.getContext('2d');
    });
    if (lostLayers.size > 0 || contexts.includes(null)) {
      return null;
    }
    let drawn = 0;
    for (const [i, [layer, which]] of made.entries()) {
      const lctx = contexts[i];
      if (!lctx) {
        continue;
      }
      lctx.setTransform(1, 0, 0, 1, 0, 0);
      lctx.clearRect(0, 0, layer.width, layer.height);
      lctx.setTransform(
        ratio * view.k,
        0,
        0,
        ratio * view.k,
        ratio * view.x,
        ratio * view.y,
      );
      lctx.strokeStyle = ctx.strokeStyle;
      lctx.lineWidth = ctx.lineWidth;
      drawn += strokeLinks(lctx, which, 1, port);
    }
    return drawn;
  };

  /** How far the view has moved since the picture was made, in whole device
   * pixels (a fraction would blur every line), or null if it has moved too far
   * for the picture to be worth drawing there. */
  const panned = (layer: { x: number; y: number }) => {
    const dx = Math.round(ratio * (view.x - layer.x));
    const dy = Math.round(ratio * (view.y - layer.y));
    return Math.abs(dx) <= canvas.width * PAN_REUSE &&
      Math.abs(dy) <= canvas.height * PAN_REUSE
      ? { dx, dy }
      : null;
  };

  /** Draws the pictures of the links onto `ctx`, in screen space, moved by
   * `dx`, `dy` device pixels from where they were made. */
  const blitLinkLayers = (
    ctx: CanvasRenderingContext2D,
    dim: number,
    dx: number,
    dy: number,
  ) => {
    const { a, b, c, d, e, f } = ctx.getTransform();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = dim;
    ctx.drawImage(layerCanvases.strong, dx, dy);
    if (loose.length > 0) {
      ctx.globalAlpha = dim * WEAK_ALPHA;
      ctx.drawImage(layerCanvases.loose, dx, dy);
    }
    ctx.setTransform(a, b, c, d, e, f);
  };

  /** Strokes the strong links at `dim` of their strength and the weak ones
   * fainter, and says how many it drew. */
  const strokeBoth = (
    ctx: CanvasRenderingContext2D,
    dim: number,
    port: Viewport,
  ) =>
    strokeLinks(ctx, strong, dim, port) +
    strokeLinks(ctx, loose, dim * WEAK_ALPHA, port);

  /** Strokes the links in what a picture moved by `dx`, `dy` device pixels
   * leaves bare: a strip along one side, and one along the top or bottom
   * between the ends of that. `ctx` has the view's transform. */
  const strokeBare = (
    ctx: CanvasRenderingContext2D,
    dim: number,
    dx: number,
    dy: number,
    port: Viewport,
  ) => {
    // In device pixels, then in the view's own coordinates.
    const left = dx > 0 ? 0 : canvas.width + dx;
    const wide = Math.abs(dx);
    const top = dy > 0 ? 0 : canvas.height + dy;
    const high = Math.abs(dy);
    const strips = [
      // The full height of the side.
      { x: left, y: 0, w: wide, h: canvas.height },
      // The rest of the top or bottom.
      {
        x: Math.max(dx, 0),
        y: top,
        w: canvas.width - wide,
        h: high,
      },
    ];
    for (const strip of strips) {
      if (strip.w === 0 || strip.h === 0) {
        continue;
      }
      const x0 = (strip.x / ratio - view.x) / view.k;
      const y0 = (strip.y / ratio - view.y) / view.k;
      const x1 = ((strip.x + strip.w) / ratio - view.x) / view.k;
      const y1 = ((strip.y + strip.h) / ratio - view.y) / view.k;
      const bare: Viewport = { ...port, x0, y0, x1, y1 };
      ctx.save();
      ctx.beginPath();
      ctx.rect(x0, y0, x1 - x0, y1 - y0);
      ctx.clip();
      strokeBoth(ctx, dim, bare);
      ctx.restore();
    }
  };

  /** Draws the links on `ctx` at `dim` of their strength, from the picture of
   * them if there is one, or once they have held still long enough to make one,
   * and says how many it drew. */
  const paintLinks = (
    ctx: CanvasRenderingContext2D,
    dim: number,
    port: Viewport,
  ): number => {
    const key = linkKey();
    const moves = noteMoves();
    // Where the view is counts for holding still, though not for whether a
    // picture is true: it can be moved.
    const place = `${key},${view.x},${view.y}`;
    still =
      !moves && place === lastKey && shownLinks === lastLinks ? still + 1 : 0;
    lastKey = place;
    lastLinks = shownLinks;
    // The picture is the links as they were when it was made, in a view that
    // may have moved since but not zoomed.
    const held =
      linkLayer?.key === key &&
      linkLayer.links === shownLinks &&
      linkLayer.at.length === seen.length &&
      linkLayer.at.every((v, i) => v === seen[i])
        ? linkLayer
        : null;
    const shift = held ? panned(held) : null;
    let how = 'direct';
    let drawn: number;
    if (held?.x === view.x && held.y === view.y) {
      how = 'cached';
    } else if (still >= STILL_PAINTS || (held && !shift)) {
      // Held still somewhere new, or panned so far that the picture is mostly
      // somewhere else: make it where the view is.
      linkLayer = null;
      const built = buildLinkLayer(ctx, port);
      if (built !== null) {
        linkLayer = {
          key,
          links: shownLinks,
          at: Float64Array.from(seen),
          x: view.x,
          y: view.y,
          drawn: built,
        };
        how = 'built';
      }
    } else if (held && shift) {
      how = 'panned';
    }
    if (linkLayer && how === 'panned' && shift) {
      drawn = linkLayer.drawn;
      blitLinkLayers(ctx, dim, shift.dx, shift.dy);
      strokeBare(ctx, dim, shift.dx, shift.dy, port);
    } else if (linkLayer && (how === 'cached' || how === 'built')) {
      drawn = linkLayer.drawn;
      blitLinkLayers(ctx, dim, 0, 0);
    } else {
      drawn = strokeBoth(ctx, dim, port);
    }
    // For tests: whether the links were stroked, were stroked into a picture
    // for next time, or came from one.
    setData('linklayer', how);
    return drawn;
  };

  /** Moves the fade a step on from the last frame, or starts its clock. */
  const stepFade = (now: number) => {
    if (emphasis === target) {
      lastFrame = 0;
      return;
    }
    // The first paint of a fade only starts its clock.
    let step = 1;
    if (!reducedMotion()) {
      step = lastFrame === 0 ? 0 : Math.min(1, (now - lastFrame) / FADE_MS);
    }
    emphasis =
      target > emphasis
        ? Math.min(target, emphasis + step)
        : Math.max(target, emphasis - step);
    lastFrame = now;
  };

  /** The entity the graph is about, over the rest and always at full
   * strength. */
  const paintSubject = (ctx: CanvasRenderingContext2D, px: number) => {
    const subject =
      current === null ? undefined : shown.find((n) => n.id === current);
    if (subject?.x === undefined) {
      return;
    }
    ctx.globalAlpha = 1;
    ctx.fillStyle = colours.current;
    ctx.strokeStyle = colours.stroke;
    ctx.lineWidth = 2 * px;
    ctx.beginPath();
    ctx.arc(subject.x, subject.y ?? 0, radius(subject) + 2, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  };

  /** Whether a node's label is drawn: it is on screen, and either the node
   * matters or is big enough at this zoom to be worth naming. */
  const labelled = (n: Node, port: Viewport) =>
    n.x !== undefined &&
    inLabelRange(n.x, n.y ?? 0, port.x0, port.x1, port.y0, port.y1) &&
    (n.id === focused || n.id === current || labelFits(radius(n), view.k));

  /** Draws the labels, and says how many. Text is drawn in screen space: the
   * same font at every zoom, so the glyphs are made once and reused, where a
   * size that follows the zoom needs them made again on every step of a
   * wheel. Positions are rounded to the display's pixels, as the glyphs are
   * placed on them anyway. */
  const paintLabels = (
    ctx: CanvasRenderingContext2D,
    port: Viewport,
    near: Set<string> | null,
  ): number => {
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.font = `${LABEL_PX}px ui-sans-serif, system-ui, sans-serif`;
    ctx.textBaseline = 'middle';
    ctx.fillStyle = colours.text;
    const snap = (v: number) => Math.round(v * ratio) / ratio;
    let labels = 0;
    for (const n of shown) {
      if (n.x === undefined || !labelled(n, port)) {
        continue;
      }
      labels++;
      ctx.globalAlpha =
        near && n.id !== focused && !near.has(n.id) ? 1 - 0.75 * emphasis : 1;
      ctx.fillText(
        n.title,
        snap(n.x * view.k + view.x + radius(n) * view.k + 3),
        snap((n.y ?? 0) * view.k + view.y),
      );
    }
    ctx.globalAlpha = 1;
    return labels;
  };

  // Repaints at most once per animation frame, however often it is asked, and
  // not at all while the page is hidden: the layout carries on, the GPU doesn't.
  const paint = (now: number) => {
    frame = 0;
    if (document.hidden) {
      lastFrame = 0;
      return;
    }
    stepFade(now);
    // Once nothing shows and nothing is wanted, the node is let go of. Not
    // before: the first frame of a fade in starts at zero with it still held.
    if (emphasis === 0 && target === 0) {
      focused = null;
    }
    const fading = emphasis !== target;
    // For tests: how strongly the highlight shows, which they wait on.
    setData('emphasis', emphasis.toFixed(2));
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      return;
    }
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.setTransform(
      ratio * view.k,
      0,
      0,
      ratio * view.k,
      ratio * view.x,
      ratio * view.y,
    );

    const near =
      focused === null ? null : (neighbours.get(focused) ?? new Set<string>());

    // Lines and text are a fixed size on screen, so the zoom is divided out.
    const px = 1 / view.k;
    const port: Viewport = {
      x0: -view.x / view.k,
      y0: -view.y / view.k,
      x1: (cssWidth - view.x) / view.k,
      y1: (cssHeight - view.y) / view.k,
      px,
    };

    // Links in one path each, dimmed when something is focused, then those
    // that touch the focus on top at full strength.
    ctx.strokeStyle = colours.link;
    ctx.lineWidth = (px * LINK_DEVICE_PX) / ratio;
    // For tests: how wide a link is on the display's pixels.
    const linkPx = (ctx.lineWidth * view.k * ratio).toFixed(3);
    setData('linkpx', linkPx);
    const dim = 1 - 0.9 * emphasis;
    const drawn = paintLinks(ctx, dim, port);
    // For tests: how many links the last paint drew, as `data-links` is only
    // how many there are to draw.
    setData('drawn', String(drawn));
    if (focused !== null) {
      const touching = incident.get(focused) ?? [];
      strokeLinks(
        ctx,
        touching.filter((l) => !l.weak),
        emphasis,
        port,
      );
      strokeLinks(
        ctx,
        touching.filter((l) => l.weak),
        WEAK_ALPHA * emphasis,
        port,
      );
    }

    ctx.fillStyle = colours.fill;
    ctx.strokeStyle = colours.stroke;

    if (focused === null) {
      ctx.globalAlpha = 1;
      ctx.lineWidth = px;
      circles(ctx, shown, () => true, port);
    } else {
      drawFocused(
        ctx,
        shown,
        focused,
        near ?? new Set<string>(),
        1 - 0.75 * emphasis,
        port,
      );
    }

    paintSubject(ctx, px);
    // For tests: how many labels were drawn.
    setData('labels', String(paintLabels(ctx, port, near)));
    if (fading) {
      repaint();
    }
  };
  const repaint = () => {
    if (frame === 0) {
      frame = requestAnimationFrame(paint);
    }
  };
  // A change of scheme changes what the stylesheet says, so ask it again.
  const retheme = () => {
    colours = readColours();
    repaint();
  };
  dark.addEventListener('change', retheme);

  const resize = () => {
    const { width, height } = canvas.getBoundingClientRect();
    cssWidth = width;
    cssHeight = height;
    ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    repaint();
  };
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  resize();
  // Moving to a screen of another density, or zooming the page, changes the
  // ratio without resizing the canvas, so nothing else would notice. A
  // resolution query matches only the ratio it was made for, so it fires once
  // and is made again for the new one.
  let density: MediaQueryList | undefined;
  const watchDensity = () => {
    density = matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    density.addEventListener('change', densityChanged, { once: true });
  };
  const densityChanged = () => {
    resize();
    watchDensity();
  };
  watchDensity();

  // Nothing is saved before there is something to save: setting the initial
  // zoom ends a zoom, which would otherwise forget the layout it is about to
  // restore.
  const save = () => {
    if (persist && nodes.length > 0) {
      remember(nodes, view);
    }
  };
  // Entities placed by this layout run and not yet settled: they are the only
  // ones free to move.
  const unsettled = new Set<string>();

  let items:
    Selection<HTMLAnchorElement, Node, HTMLElement, unknown> | undefined;
  // The links carry where their entity is, but only once the layout is still:
  // `settled` says when. Nothing in the page reads them, but tests do.
  const settle = (still: boolean) => {
    canvas.dataset.settled = String(still);
    // For tests: whether the layout is in a worker, as it should be, or has
    // fallen back to the page's own thread.
    canvas.dataset.layout = layout.where();
    if (!still) {
      return;
    }
    items
      ?.attr('data-x', (n) => n.x ?? null)
      .attr('data-y', (n) => n.y ?? null);
  };

  const onFrame = (frame: Frame) => {
    if (frame.generation !== generation) {
      return;
    }
    const { position } = frame;
    for (const [i, n] of laidOut.entries()) {
      // A node being dragged is where the pointer has it, which is newer than
      // anything the layout has heard.
      if (n === dragged && moved) {
        continue;
      }
      n.x = position[2 * i];
      n.y = position[2 * i + 1];
    }
    // A `done` that was already on its way when the drag began says nothing
    // about the layout now: `stir` has it moving again, and it says so itself
    // once the drag lets go.
    if (frame.state === 'running' || (dragged && moved)) {
      repaint();
      return;
    }
    unsettled.clear();
    save();
    settle(true);
    repaint();
    // With no remembered view, frame the layout once it has found its shape,
    // unless the person has already taken the view into their own hands.
    if (tracking) {
      tracking = false;
      fit(null, true);
    }
  };

  // True while the view is ours to frame: no remembered view, and no pan or zoom yet.
  let tracking = cachedTransform() === null;

  /** The entity under a point in the canvas's own pixels, if any. */
  const nodeAt = ([px, py]: [number, number]): Node | undefined => {
    const x = (px - view.x) / view.k;
    const y = (py - view.y) / view.k;
    let best: Node | undefined;
    let nearest = Infinity;
    for (const n of shown) {
      if (n.x === undefined || n.y === undefined) {
        continue;
      }
      const away = Math.hypot(n.x - x, n.y - y);
      if (away < radius(n) + 3 / view.k && away < nearest) {
        nearest = away;
        best = n;
      }
    }
    return best;
  };

  /** Whether the layout's entity at this node's index is still this node: an
   * update that removed it gives the index to another. */
  const holds = (n: Node): n is Node & { index: number } =>
    n.index !== undefined && nodes[n.index] === n;

  const behaviour: ZoomBehavior<HTMLCanvasElement, unknown> = zoom<
    HTMLCanvasElement,
    unknown
  >()
    .scaleExtent([0.1, 4])
    // A press on a node is a drag of the node, not a pan.
    .filter((event: Event) => {
      if (
        (event.type === 'mousedown' || event.type === 'touchstart') &&
        nodeAt(pointer(event, canvas))
      ) {
        return false;
      }
      return (
        (!(event as MouseEvent).ctrlKey || event.type === 'wheel') &&
        !(event as MouseEvent).button
      );
    })
    .on(
      'zoom',
      (event: { transform: ZoomTransform; sourceEvent?: unknown }) => {
        if (event.sourceEvent) {
          tracking = false;
        }
        view = event.transform;
        const vStr = `${view.x},${view.y},${view.k}`;
        if (canvas.dataset.view !== vStr) {
          canvas.dataset.view = vStr;
        }
        repaint();
      },
    )
    .on('end', save);
  root.call(behaviour);
  root.on('dblclick.zoom', null);
  const { width, height } = canvas.getBoundingClientRect();
  const start = cachedTransform();
  root.call(
    behaviour.transform,
    start
      ? zoomIdentity.translate(start.x, start.y).scale(start.k)
      : zoomIdentity.translate(width / 2, height / 2),
  );

  /** Frames these entities (the main body of the graph if none are given). */
  const fit = (ids: Set<string> | null, animate: boolean) => {
    const wanted =
      ids ??
      largestGroup(
        shown.map((n) => n.id),
        edges,
      );
    const box = canvas.getBoundingClientRect();
    const target = fitTransform(
      shown
        .filter(
          (n) => wanted.has(n.id) && n.x !== undefined && n.y !== undefined,
        )
        .map((n) => ({ x: n.x!, y: n.y!, r: radius(n) })),
      box.width,
      box.height,
      // Zooming in on a few is welcome; blowing the whole graph up isn't.
      ids
        ? { pad: 0.3, minScale: 0.1, maxScale: 2.5 }
        : { pad: 0.08, minScale: 0.1, maxScale: 1 },
    );
    if (!target) {
      return;
    }
    const to = zoomIdentity.translate(target.x, target.y).scale(target.k);
    // Animated unless the person has asked for less motion.
    if (
      animate &&
      !window.matchMedia('(prefers-reduced-motion: reduce)').matches
    ) {
      root.transition().duration(600).call(behaviour.transform, to);
    } else {
      root.call(behaviour.transform, to);
    }
  };
  root.on('dblclick.fit', (event: MouseEvent) => {
    if (!nodeAt(pointer(event, canvas))) {
      fit(null, true);
    }
  });

  const reducedMotion = () =>
    window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  // A pointer that only passes over a node shouldn't light the graph up, so
  // a highlight from nothing waits for it to rest. Moving from one node to
  // another, or back onto one that is fading out, is a change of what is
  // already showing and so is not held back.
  let intent: { id: string; timer: number } | undefined;
  const forget = () => {
    if (intent) {
      clearTimeout(intent.timer);
      intent = undefined;
    }
  };
  const highlightNow = (id: string) => {
    focused = id;
    target = 1;
    repaint();
  };
  const focus = (id: string | null, wait: 'rest' | 'now' = 'rest') => {
    if (id === null) {
      forget();
      if (target !== 0) {
        target = 0;
        repaint();
      }
      return;
    }
    if (intent?.id === id && wait === 'rest') {
      return;
    }
    forget();
    if (focused === id && target === 1) {
      return;
    }
    if (wait === 'now' || emphasis > 0) {
      highlightNow(id);
    } else {
      intent = {
        id,
        timer: window.setTimeout(() => {
          intent = undefined;
          highlightNow(id);
        }, INTENT_MS),
      };
    }
  };
  root.on('mousemove.focus', (event: MouseEvent) => {
    if (dragged) {
      return;
    }
    const n = nodeAt(pointer(event, canvas));
    canvas.style.cursor = n ? 'pointer' : '';
    focus(n?.id ?? null);
  });
  root.on('mouseleave.focus', () => {
    if (!dragged) {
      focus(null);
    }
  });
  // A drag that doesn't move ends in a click; one that does, doesn't.
  root.on('click.open', (event: MouseEvent) => {
    const n = nodeAt(pointer(event, canvas));
    if (!n) {
      return;
    }
    // Alt-click looks closer instead of opening.
    if (event.altKey) {
      fit(new Set([n.id, ...(neighbours.get(n.id) ?? [])]), true);
    } else {
      open(n.id, event.shiftKey);
    }
  });

  // d3-drag reports a drag in the subject's own coordinates: the subject's
  // position plus how far the pointer has moved. So the subject is where the
  // node is in the canvas's pixels, not its place in the graph's space, which
  // is what makes the node stay under the pointer where it was grabbed.
  interface Grab {
    x: number;
    y: number;
    node: Node;
  }
  type Drag = D3DragEvent<HTMLCanvasElement, unknown, Grab>;
  const dragging = drag<HTMLCanvasElement, unknown, Grab | undefined>()
    .container(canvas)
    .subject(
      (event: D3DragEvent<HTMLCanvasElement, unknown, Grab | undefined>) => {
        const node = nodeAt([event.x, event.y]);
        return (
          node && {
            x: (node.x ?? 0) * view.k + view.x,
            y: (node.y ?? 0) * view.k + view.y,
            node,
          }
        );
      },
    )
    // Pressing starts a drag, but nothing is disturbed until the pointer
    // moves: a click that stays on the graph (Alt, or Shift) must not stir it.
    .on('start', (event: Drag) => {
      dragged = event.subject.node;
      moved = false;
      focus(dragged.id, 'now');
    })
    .on('drag', (event: Drag) => {
      const n = event.subject.node;
      if (!moved) {
        moved = true;
        settle(false);
        // Let everything go, so the rest can untangle around the dragged node.
        layout.send({ kind: 'stir' });
      }
      n.x = (event.x - view.x) / view.k;
      n.y = (event.y - view.y) / view.k;
      repaint();
      if (holds(n)) {
        layout.send({ kind: 'grab', index: n.index, x: n.x, y: n.y });
      }
      canvas.dataset.grabbed = `${event.x},${event.y}`;
    })
    .on('end', (event: Drag) => {
      if (moved) {
        layout.send({ kind: 'cool' });
      }
      const n = event.subject.node;
      if (holds(n)) {
        layout.send({ kind: 'drop', index: n.index });
      }
      dragged = null;
      delete canvas.dataset.grabbed;
    });
  root.call(dragging);

  /** The nodes for `data`: those already here are kept as they were, with the
   * new title and degree, and the rest start where they were last put. */
  const adoptNodes = (data: Connections) => {
    const known = new Map(nodes.map((n) => [n.id, n]));
    const degree = new Map<string, number>();
    neighbours = neighbourhood(data.edges, degree);
    nodes = data.nodes.map(({ id, title }) => {
      const node: Node = known.get(id) ?? { id, title, degree: 0 };
      node.title = title;
      node.degree = degree.get(id) ?? 0;
      if (node.x === undefined || node.y === undefined) {
        const remembered = cachedPosition(id);
        if (remembered) {
          node.x = remembered.x;
          node.y = remembered.y;
        }
      }
      return node;
    });
    // A new entity starts beside one it links to, if that has a place, or
    // near the middle, so it doesn't fly in from nowhere and shove the rest.
    placeNew(nodes, neighbours, unsettled, cachedPosition);
  };

  /** The links for `data`, with each node's links to hand. */
  const adoptLinks = (data: Connections) => {
    links = data.edges.map(({ source, target, weak }) => ({
      source,
      target,
      weak,
    }));
    // A link's ends are IDs until they are found: `paint` draws a link
    // between the nodes, and one left as IDs is not drawn. Whether or not
    // anything moves, every link whose ends are there is joined to them.
    for (const [i, n] of nodes.entries()) {
      n.index = i;
    }
    const byId = new Map(nodes.map((n) => [n.id, n]));
    for (const l of links) {
      const from = byId.get(l.source as string);
      const to = byId.get(l.target as string);
      if (from && to) {
        l.source = from;
        l.target = to;
      }
    }
  };

  /** What is drawn: the entities and links of `data`, which is some of what
   * `adoptNodes` and `adoptLinks` took from the whole graph. */
  const adoptShown = (data: Connections) => {
    const entities = new Set(data.nodes.map((n) => n.id));
    const key = (source: string, target: string, weak: boolean) =>
      `${source}\0${target}\0${weak}`;
    const wanted = new Set(
      data.edges.map((e) => key(e.source, e.target, e.weak)),
    );
    shown = nodes.filter((n) => entities.has(n.id));
    shownLinks = links.filter(
      (l) =>
        typeof l.source === 'object' &&
        typeof l.target === 'object' &&
        wanted.has(key(l.source.id, l.target.id, l.weak)),
    );
    edges = data.edges;
    strong = shownLinks.filter((l) => !l.weak);
    loose = shownLinks.filter((l) => l.weak);
    incident = new Map();
    for (const l of shownLinks) {
      for (const end of [l.source, l.target] as Node[]) {
        const list = incident.get(end.id);
        if (list) {
          list.push(l);
        } else {
          incident.set(end.id, [l]);
        }
      }
    }
  };

  /** Which nodes are held where they are while the new ones find their places
   * (none, with nothing new, so the layout is left still). */
  const heldNodes = (hot: boolean): Uint8Array => {
    const held = new Uint8Array(nodes.length);
    if (!hot) {
      return held;
    }
    for (const [i, n] of nodes.entries()) {
      // The node under the pointer is where the pointer has it, not where
      // it was last saved.
      if (unsettled.has(n.id) || n === dragged) {
        continue;
      }
      const remembered = cachedPosition(n.id);
      n.x = remembered?.x ?? n.x;
      n.y = remembered?.y ?? n.y;
      held[i] = 1;
    }
    return held;
  };

  /** The layout's problem: the nodes and the links whose ends are found. */
  const problemFor = (held: Uint8Array): Problem => {
    const wired = links.filter(
      (l) => typeof l.source === 'object' && typeof l.target === 'object',
    );
    return {
      degree: nodes.map((n) => n.degree),
      position: Float64Array.from(nodes.flatMap((n) => [n.x ?? 0, n.y ?? 0])),
      held,
      ends: Uint32Array.from(
        wired.flatMap((l) => [
          (l.source as Node).index ?? 0,
          (l.target as Node).index ?? 0,
        ]),
      ),
      weak: Uint8Array.from(wired, (l) => (l.weak ? 1 : 0)),
    };
  };

  return {
    update(all, data = all) {
      const changed = all !== lastAll;
      if (changed) {
        lastAll = all;
        adoptNodes(all);
        adoptLinks(all);
      }
      adoptShown(data);
      // For tests: how many links are drawn (those whose ends were found), and
      // how many of them are weak.
      canvas.dataset.links = String(shownLinks.length);
      canvas.dataset.weak = String(shownLinks.filter((l) => l.weak).length);

      items = select(list)
        .selectAll<HTMLAnchorElement, Node>('a')
        .data(shown, (n) => n.id)
        .join((enter) =>
          enter
            .append('a')
            .on('click', (event: MouseEvent, n) => {
              event.preventDefault();
              open(n.id, event.shiftKey);
            })
            .on('focus', (_event, n) => {
              focus(n.id);
            })
            .on('blur', () => {
              focus(null);
            }),
        )
        .attr('href', (n) => hrefOf(n.id))
        .attr('aria-label', (n) => n.title)
        .attr('aria-current', (n) => (n.id === current ? 'page' : null))
        .text((n) => n.title);

      // Only a change to the graph itself is the layout's business: a change
      // of what is shown leaves it, and so everything's place, alone.
      if (!changed) {
        linkLayer = null;
        if (tracking) {
          fit(null, false);
        }
        repaint();
        return;
      }
      // Entities that have a position are held there while the new ones find
      // theirs; with nothing new the layout is left still.
      const hot = unsettled.size > 0;
      const problem = problemFor(heldNodes(hot));
      generation += 1;
      laidOut = nodes;
      layout.send({
        kind: 'set',
        generation,
        problem,
        heat: hot ? 'hot' : 'cold',
      });
      // A drag in progress is held again, at its node's index in this problem.
      if (dragged && holds(dragged)) {
        layout.send({
          kind: 'grab',
          index: dragged.index,
          x: dragged.x ?? 0,
          y: dragged.y ?? 0,
        });
      }
      if (hot) {
        settle(false);
      } else {
        save();
        settle(true);
      }
      if (tracking) {
        fit(null, false);
      }
      repaint();
    },
    tune(forces) {
      layout.send({ kind: 'tune', forces });
    },
    fit: () => {
      fit(null, true);
    },
    highlight(id) {
      current = id;
      // Links carry it for assistive technology, and for tests.
      items?.attr('aria-current', (n) => (n.id === id ? 'page' : null));
      repaint();
    },
    stop() {
      forget();
      layout.close();
      save();
      linkLayer = null;
      layerCanvases.strong.width = 0;
      layerCanvases.loose.width = 0;
      cancelAnimationFrame(frame);
      observer.disconnect();
      density?.removeEventListener('change', densityChanged);
      dark.removeEventListener('change', retheme);
      root.interrupt();
      root
        .on('.zoom', null)
        .on('.fit', null)
        .on('.focus', null)
        .on('.open', null)
        .on('.drag', null);
    },
  };
}

const OPTIONS: [keyof GraphShow, string, string][] = [
  [
    'propertyLinks',
    'Property links',
    'Draws the faint lines a property makes. A book with author:: [[Jane]] is joined to the `author` property, and so is Jane. Off, only links written in the text are drawn.',
  ],
  [
    'journals',
    'Journal pages',
    'Shows the daily journal pages and their links. Off, they are left out, and so are pages only a journal links to, unless Orphan pages is ticked.',
  ],
  [
    'emptyLeaves',
    'Empty leaf pages',
    'Shows pages that have nothing written on them and are linked from just one place, usually a link made to a page nobody has written yet. Off, they are left out.',
  ],
  [
    'orphans',
    'Orphan pages',
    'Shows pages with no links in or out, once the other choices have hidden what they hide. Off, they are left out.',
  ],
];

/** The circled "i" beside an option, which opens a note on what it controls.
 * Pressing it again or Escape closes the note and keeps focus on the button. */
function Info({
  label,
  open,
  controls,
  toggle,
}: {
  label: string;
  open: boolean;
  controls: string;
  toggle: () => void;
}) {
  return (
    <button
      type="button"
      aria-controls={open ? controls : undefined}
      aria-label={`About ${label}`}
      aria-expanded={open}
      onClick={toggle}
      className="grid size-5 shrink-0 place-items-center rounded-full border border-control text-xs italic leading-none hover:bg-surface coarse:size-11"
    >
      i
    </button>
  );
}

/** What an option's note says, beside its row. */
function Note({ id, children }: { id: string; children: string }) {
  return (
    <p
      id={id}
      role="note"
      className="max-w-72 rounded border border-border bg-surface p-2 text-xs text-ink-muted"
    >
      {children}
    </p>
  );
}

/** A tick box among the force options, with its circled "i" and the note that
 * opens beside it. */
function ForceToggle({
  label,
  help,
  id,
  checked,
  open,
  toggleInfo,
  change,
}: {
  label: string;
  help: string;
  id: string;
  checked: boolean;
  open: boolean;
  toggleInfo: () => void;
  change: (on: boolean) => void;
}) {
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center gap-2">
        <label className="flex flex-1 items-center gap-2 coarse:min-h-11">
          <input
            type="checkbox"
            checked={checked}
            onChange={(e) => {
              change(e.target.checked);
            }}
          />
          <span>{label}</span>
        </label>
        <Info label={label} open={open} controls={id} toggle={toggleInfo} />
      </div>
      {open && <Note id={id}>{help}</Note>}
    </div>
  );
}

function Canvas() {
  const all = useDeferredRead((g) => g.connections(), []);
  return all ? <Drawn all={all} /> : <Skeleton className="m-3 h-64" />;
}

function Drawn({ all }: Readonly<{ all: Connections }>) {
  const [show, setShow] = useState<GraphShow>(HIDE_ALL);
  const [panel, setPanel] = useState(false);
  const [forces, setForces] = useState<Forces>(loadForces);
  // The option whose note is open; one at a time keeps the panel short.
  const [info, setInfo] = useState<string | null>(null);
  const panelId = useId();
  const data = useMemo(() => filterConnections(all, show), [all, show]);
  const view = useView();
  const router = useRouter();
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const drawing = useRef<Drawing | null>(null);
  // d3 outlives renders, so it is given the latest of these when it needs them.
  const latest = useRef({ view, router });
  latest.current = { view, router };

  useEffect(() => {
    const list = listRef.current!;
    drawing.current = draw(
      canvasRef.current!,
      list,
      (id, aside) => {
        const { view, router } = latest.current;
        router.push(aside ? view.toSide(id) : view.toMain(id));
      },
      (id) =>
        (process.env.NEXT_PUBLIC_QUIDDITY_BASE_PATH ?? '') +
        latest.current.view.toMain(id),
    );
    return () => {
      drawing.current?.stop();
      drawing.current = null;
      list.replaceChildren();
    };
  }, []);

  useEffect(() => {
    drawing.current?.tune(forces);
    saveForces(forces);
  }, [forces]);

  useEffect(() => drawing.current?.update(all, data), [all, data]);

  return (
    <div
      role="group"
      aria-label="Graph of entities"
      className="relative h-full min-h-80"
    >
      <canvas
        ref={canvasRef}
        aria-hidden
        className="absolute inset-0 size-full touch-none"
      />
      {/* The same entities as links, for keyboards and screen readers. */}
      <div ref={listRef} className="sr-only" />
      <Button
        compact
        variant="overlay"
        onClick={() => drawing.current?.fit()}
        className="absolute right-3 top-3"
      >
        Reset view
      </Button>
      <div className="absolute left-3 top-3 flex flex-col items-start gap-1">
        <Button
          compact
          variant="overlay"
          aria-expanded={panel}
          aria-controls={panelId}
          onClick={() => {
            setPanel(!panel);
          }}
        >
          {panel ? 'Hide options' : 'Options'}
        </Button>
        <div
          id={panelId}
          role="group"
          aria-label="Graph options"
          hidden={!panel}
          onKeyDown={(e) => {
            if (e.key === 'Escape' && info !== null) {
              e.stopPropagation();
              setInfo(null);
              e.currentTarget
                .querySelector<HTMLElement>('button[aria-expanded="true"]')
                ?.focus();
            }
          }}
          className="flex flex-col gap-1 rounded border border-border bg-surface/90 p-2 text-sm shadow-overlay"
        >
          {OPTIONS.map(([key, label, help]) => (
            <div key={key} className="flex flex-col gap-1">
              <div className="flex items-center gap-2">
                <label className="flex flex-1 items-center gap-2 coarse:min-h-11">
                  <input
                    type="checkbox"
                    checked={show[key]}
                    onChange={(e) => {
                      setShow({ ...show, [key]: e.target.checked });
                    }}
                  />
                  {label}
                </label>
                <Info
                  label={label}
                  open={info === key}
                  controls={`${panelId}-${key}`}
                  toggle={() => {
                    setInfo(info === key ? null : key);
                  }}
                />
              </div>
              {info === key && <Note id={`${panelId}-${key}`}>{help}</Note>}
            </div>
          ))}
          {FORCE_CONTROLS.map(({ key, label, min, max, step, help }) => (
            <div key={key} className="flex flex-col gap-1">
              <div className="flex items-center gap-2">
                <label className="flex flex-1 items-center justify-between gap-2">
                  {label}
                  <input
                    type="range"
                    className="coarse:min-h-11"
                    min={min}
                    max={max}
                    step={step}
                    value={forces[key]}
                    onChange={(e) => {
                      setForces({ ...forces, [key]: e.target.valueAsNumber });
                    }}
                  />
                </label>
                <Info
                  label={label}
                  open={info === key}
                  controls={`${panelId}-${key}`}
                  toggle={() => {
                    setInfo(info === key ? null : key);
                  }}
                />
              </div>
              {info === key && <Note id={`${panelId}-${key}`}>{help}</Note>}
            </div>
          ))}
          <ForceToggle
            label="Slack follows the busier end"
            help={SLACK_END_HELP}
            id={`${panelId}-slackEnd`}
            checked={forces.slackEnd === 'greater'}
            open={info === 'slackEnd'}
            toggleInfo={() => {
              setInfo(info === 'slackEnd' ? null : 'slackEnd');
            }}
            change={(on) => {
              setForces({ ...forces, slackEnd: on ? 'greater' : 'fewer' });
            }}
          />
          <ForceToggle
            label="Keep the two busiest on a line"
            help={HUB_PIN_HELP}
            id={`${panelId}-hubPin`}
            checked={forces.hubPin === 'pinned'}
            open={info === 'hubPin'}
            toggleInfo={() => {
              setInfo(info === 'hubPin' ? null : 'hubPin');
            }}
            change={(on) => {
              setForces({ ...forces, hubPin: on ? 'pinned' : 'free' });
            }}
          />
          <Button
            compact
            variant="overlay"
            disabled={
              forces.slackEnd === DEFAULT_FORCES.slackEnd &&
              forces.hubPin === DEFAULT_FORCES.hubPin &&
              FORCE_CONTROLS.every(
                ({ key }) => forces[key] === DEFAULT_FORCES[key],
              )
            }
            onClick={() => {
              setForces(DEFAULT_FORCES);
            }}
          >
            Reset forces
          </Button>
        </div>
      </div>
      {data.nodes.length === 0 && (
        <p className="absolute inset-x-0 top-16 text-center text-ink-muted">
          Nothing to draw.
        </p>
      )}
    </div>
  );
}

/** Every entity as a point, and the links between them as lines. */
export function GraphView() {
  return (
    <Region
      pending={<Skeleton className="m-6 h-64" />}
      failed={(error) => (
        <p className="p-6">The graph could not be drawn: {error.message}</p>
      )}
    >
      <Canvas />
    </Region>
  );
}
