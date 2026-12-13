import type { SlackEnd } from './graph-style';

/** Whether the two busiest entities are held to a line. */
export type HubPin = 'free' | 'pinned';

/**
 * The weights the graph view's force layout runs on, which the options panel
 * lets a person adjust. The defaults are what the layout was built with: the
 * forces follow the Logseq graph viewer's.
 */
export interface Forces {
  /** How hard every link pulls, as a multiple of its natural strength. */
  linkStrength: number;
  /** How far a link's pull falls with the links its ends have: the strength
   * is divided by the links of the end `slackEnd` picks, raised to this. 0 pulls
   * every link alike, 1 is d3's default, and more lets hubs go further. */
  linkDegreeScaling: number;
  /** Which end of a link its slack follows: the one with fewer links or the
   * one with more. */
  slackEnd: SlackEnd;
  /** How long a link would like to be, in graph space. */
  linkDistance: number;
  /** How hard nodes push each other apart. */
  repulsion: number;
  /** How hard everything is pulled to the middle. */
  centring: number;
  /** How much room a node keeps, as a multiple of its own radius. */
  spacing: number;
  /** Whether the two entities with the most links are held to the line
   * through where they were when this was chosen, free to move along it, so
   * that the layout can't turn about the middle. */
  hubPin: HubPin;
}

export const DEFAULT_FORCES: Forces = {
  linkStrength: 1,
  linkDegreeScaling: 1,
  slackEnd: 'fewer',
  linkDistance: 60,
  repulsion: 40,
  centring: 0.02,
  spacing: 1.25,
  hubPin: 'free',
};

/** The weights a slider sets, which is all of them but the two choices. */
type Weight = Exclude<keyof Forces, 'slackEnd' | 'hubPin'>;

/** One slider in the options panel. */
export interface ForceControl {
  key: Weight;
  label: string;
  min: number;
  max: number;
  step: number;
  /** What it does to the layout, and what moving it looks like. */
  help: string;
}

export const FORCE_CONTROLS: readonly ForceControl[] = [
  {
    key: 'linkStrength',
    label: 'Link strength',
    min: 0,
    max: 3,
    step: 0.05,
    help: 'How hard each link pulls the two entities it joins towards the length below. Raise it and linked entities snap together into tight clumps; lower it and links go slack, the graph sprawls and repulsion wins. At 0 links pull nothing, so repulsion, the pull to the middle and node spacing shape it.',
  },
  {
    key: 'linkDegreeScaling',
    label: 'Link slack between hubs',
    min: 0,
    max: 2,
    step: 0.05,
    help: "A link between two well-linked entities is made weaker, so hubs don't drag each other into a knot. This is how much weaker. At 0 every link pulls alike whatever its ends' links (a property link still pulls less than a written one), so hubs bunch up; at 1 (the usual) a link's pull is divided by the fewer links its two ends have; higher still lets hubs drift far apart and leaves their neighbours dangling loosely.",
  },
  {
    key: 'linkDistance',
    label: 'Link length',
    min: 10,
    max: 200,
    step: 5,
    help: 'The length a link would like to be, before the other forces have their say. Raise it and the whole graph spreads out, with longer lines; lower it and everything draws in. It matters most when links are strong.',
  },
  {
    key: 'repulsion',
    label: 'Node repulsion',
    min: 0,
    max: 200,
    step: 5,
    help: "How hard every node pushes every other away, linked or not. Raise it and clusters spread out and separate; lower it and the graph packs together, and at 0 nothing pushes nodes apart except the room each keeps for itself (node spacing). It doesn't depend on a node's size.",
  },
  {
    key: 'centring',
    label: 'Pull to the middle',
    min: 0,
    max: 0.2,
    step: 0.005,
    help: 'How hard everything is pulled towards the middle. Raise it and the graph draws into a compact blob, and loose entities and separate groups crowd in around the main one; lower it and they drift outwards, so unconnected pieces can end up far apart.',
  },
  {
    key: 'spacing',
    label: 'Node spacing',
    min: 1,
    max: 3,
    step: 0.05,
    help: "How much room a node keeps to itself, as a multiple of its own size, so that nodes don't overlap. Raise it and big nodes keep their distance; at 1 they just touch. It only matters where nodes are crowded.",
  },
];

/** What the "slack follows the busier end" box says about itself. */
export const SLACK_END_HELP =
  "Which end of a link sets how slack it is. Unticked, the end with fewer links does, so a hub's link to a leaf stays firm and leaves cluster tightly round it. Ticked, the end with more links does, so each of a hub's links is slack in proportion to its size: leaves hang in a loose halo, and repulsion has more say. You may want Link strength higher to compensate.";

/** What the "keep the two busiest on a line" box says about itself. */
export const HUB_PIN_HELP =
  "Holds the two entities with the most links on the straight line through where they are when you tick this (or, if it was already ticked when the graph opened, where they were left, once the layout has settled), free to slide along it relative to each other. A force layout has nothing to fix its orientation, so it tends to turn in place whenever the options change; with these two held on a line it can't turn. The line keeps its direction but isn't nailed down: the layout's forces, the pull to the middle above all, can carry it sideways, so it drifts towards passing through the middle. Unticked, nothing is held. Drag one of them and the line is dropped; once the layout has settled again, the two are held to the new line through where they ended up. Untick and tick to pick a new line at any time.";

const KEY = 'quiddity.graph-forces';

/** The weights this device last used, with the default for any it has none
 * for or can't read. */
export function loadForces(): Forces {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    const forces = { ...DEFAULT_FORCES };
    if (typeof stored === 'object' && stored !== null) {
      for (const { key, min, max } of FORCE_CONTROLS) {
        const value: unknown = (stored as Record<string, unknown>)[key];
        if (typeof value === 'number' && value >= min && value <= max) {
          forces[key] = value;
        }
      }
      const end = (stored as Record<string, unknown>).slackEnd;
      if (end === 'fewer' || end === 'greater') {
        forces.slackEnd = end;
      }
      const pin = (stored as Record<string, unknown>).hubPin;
      if (pin === 'free' || pin === 'pinned') {
        forces.hubPin = pin;
      }
    }
    return forces;
  } catch (error) {
    console.info("Couldn't read the graph's forces", error);
    return { ...DEFAULT_FORCES };
  }
}

/** Remembers the weights for the next start. */
export function saveForces(forces: Forces): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(forces));
  } catch (error) {
    console.info("Couldn't keep the graph's forces", error);
  }
}
