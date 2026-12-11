/**
 * The weights the graph view's force layout runs on, which the options panel
 * lets a person adjust. The defaults are what the layout was built with: the
 * forces follow the Logseq graph viewer's.
 */
export interface Forces {
  /** How hard every link pulls, as a multiple of its natural strength. */
  linkStrength: number;
  /** How far a link's pull falls with the links its ends have: the strength
   * is divided by the fewer of the two ends' links raised to this. 0 pulls
   * every link alike, 1 is d3's default, and more lets hubs go further. */
  linkDegreeScaling: number;
  /** How long a link would like to be, in graph space. */
  linkDistance: number;
  /** How hard nodes push each other apart. */
  repulsion: number;
  /** How hard everything is pulled to the middle. */
  centring: number;
  /** How much room a node keeps, as a multiple of its own radius. */
  spacing: number;
}

export const DEFAULT_FORCES: Forces = {
  linkStrength: 1,
  linkDegreeScaling: 1,
  linkDistance: 60,
  repulsion: 40,
  centring: 0.02,
  spacing: 1.25,
};

/** One slider in the options panel. */
export interface ForceControl {
  key: keyof Forces;
  label: string;
  min: number;
  max: number;
  step: number;
}

export const FORCE_CONTROLS: readonly ForceControl[] = [
  { key: 'linkStrength', label: 'Link strength', min: 0, max: 3, step: 0.05 },
  {
    key: 'linkDegreeScaling',
    label: 'Link slack between hubs',
    min: 0,
    max: 2,
    step: 0.05,
  },
  { key: 'linkDistance', label: 'Link length', min: 10, max: 200, step: 5 },
  { key: 'repulsion', label: 'Node repulsion', min: 0, max: 200, step: 5 },
  {
    key: 'centring',
    label: 'Pull to the middle',
    min: 0,
    max: 0.2,
    step: 0.005,
  },
  { key: 'spacing', label: 'Node spacing', min: 1, max: 3, step: 0.05 },
];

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
