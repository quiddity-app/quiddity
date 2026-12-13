import {
  forceCollide,
  forceLink,
  forceManyBody,
  forceSimulation,
  forceX,
  forceY,
  type Simulation,
  type SimulationLinkDatum,
  type SimulationNodeDatum,
} from 'd3-force';

import { DEFAULT_FORCES, type Forces, type HubPin } from './graph-forces';
import { linkStrength, linkWeight, radius } from './graph-style';

/**
 * The graph view's force layout, with nothing of the page in it, so that it
 * can run in a worker (`layout.worker.ts`) and be tested in Node. It speaks in
 * indices and flat typed arrays, which are cheap to send between threads: the
 * page keeps its own nodes and copies positions into them.
 */

/** What to lay out. Entity `i` is `degree[i]` links big and starts at
 * `position[2i], position[2i + 1]`; `held[i]` is 1 for one that must stay
 * there until the layout ends. Link `j` joins `ends[2j]` and `ends[2j + 1]`,
 * and is weak if `weak[j]` is 1. */
export interface Problem {
  degree: number[];
  position: Float64Array;
  held: Uint8Array;
  ends: Uint32Array;
  weak: Uint8Array;
}

/** Whether a new problem starts the layout moving or leaves it where it is. */
export type Heat = 'hot' | 'cold';

/** Whether the layout is still moving, or has found its shape. */
export type State = 'running' | 'done';

/** Where everything is, as the layout last left it. */
export interface Frame {
  /** The problem these positions are for: a frame from an earlier one is no
   * use once the entities have changed. */
  generation: number;
  position: Float64Array;
  alpha: number;
  state: State;
}

/** What the page can ask of a layout, wherever it runs. */
export type Command =
  | { kind: 'set'; generation: number; problem: Problem; heat: Heat }
  | { kind: 'grab'; index: number; x: number; y: number }
  | { kind: 'drop'; index: number }
  | { kind: 'tune'; forces: Forces }
  | { kind: 'stir' }
  | { kind: 'cool' }
  | { kind: 'stop' };

interface Body extends SimulationNodeDatum {
  degree: number;
}

/** The line two entities are held to: a point on it, and a unit direction. */
interface Line {
  x: number;
  y: number;
  dx: number;
  dy: number;
}

/** Whether a line already held stays as it is. */
type LineKept = 'kept' | 'fresh';

type Spring = SimulationLinkDatum<Body> & { weak: boolean };

/** How hot a drag keeps the layout, so the rest untangles around the node. */
const STIRRED = 0.2;

export class Layout {
  private readonly simulation: Simulation<Body, Spring>;
  private bodies: Body[] = [];
  private generation = 0;
  private pinned: Body[] = [];
  private line: Line | undefined;
  /** Set while a layout that is finding its shape is to be pinned once it has. */
  private waiting = false;
  /** Whether one of the two is being dragged, and so is not to be pinned yet. */
  private dragging = false;
  private pinning: HubPin = DEFAULT_FORCES.hubPin;

  constructor(private readonly report: (frame: Frame) => void) {
    this.simulation = forceSimulation<Body>()
      // A link names its ends by index, which is d3's default.
      .force('link', forceLink<Body, Spring>())
      .force('charge', forceManyBody<Body>())
      .force('collide', forceCollide<Body>())
      // Loose islands drift towards the middle rather than away for good.
      .force('x', forceX<Body>())
      .force('y', forceY<Body>())
      .force('pin', () => {
        this.hold();
      })
      .stop();
    this.weigh(DEFAULT_FORCES);
    this.simulation.on('tick', () => {
      this.send('running');
    });
    this.simulation.on('end', () => {
      this.simulation.stop();
      if (this.waiting) {
        this.waiting = false;
        this.pin('fresh');
      }
      this.release();
      this.send('done');
    });
  }

  /** Lays out `problem`, hot if the entities are to find their places, or
   * cold if they are already where they belong. A cold layout says nothing:
   * the page already has the positions it gave. */
  set(generation: number, problem: Problem, heat: Heat) {
    this.generation = generation;
    this.bodies = problem.degree.map((degree, i) => {
      const held = problem.held[i] === 1;
      const x = problem.position[2 * i] ?? 0;
      const y = problem.position[2 * i + 1] ?? 0;
      return {
        degree,
        x,
        y,
        fx: held ? x : null,
        fy: held ? y : null,
      };
    });
    const springs: Spring[] = [];
    for (let j = 0; j < problem.weak.length; j++) {
      springs.push({
        source: problem.ends[2 * j] ?? 0,
        target: problem.ends[2 * j + 1] ?? 0,
        weak: problem.weak[j] === 1,
      });
    }
    // Entities already placed are where they belong, so the line can be taken
    // from them now. Ones that are still finding their places aren't: wait
    // for the layout to settle.
    // A cold problem stops the simulation, which never says it has ended, so
    // what was waiting for that is done now unless a drag is still going.
    this.waiting =
      this.pinning === 'pinned' &&
      (heat === 'hot' || (this.waiting && this.dragging));
    if (this.waiting) {
      this.pinned = [];
      this.line = undefined;
    } else {
      // The same line if there was one, bound to the new bodies, so that a
      // change elsewhere doesn't pick another.
      this.pin('kept');
    }
    this.simulation.nodes(this.bodies);
    this.simulation
      .force<ReturnType<typeof forceLink<Body, Spring>>>('link')
      ?.links(springs);
    if (heat === 'hot') {
      this.simulation.alpha(1).restart();
    } else {
      this.simulation.alpha(0).stop();
    }
  }

  /** Holds the two pinned entities to their line. The line's direction is
   * fixed, which is what stops the layout turning, but it is free to slide
   * sideways: it follows the pair's average sideways movement, so the
   * layout's other forces (the pull to the middle most of all) carry it
   * towards the origin. Each entity is then put on the shifted line, and made
   * to move along it. A drag's `fx`/`fy` are applied after the forces, so a
   * drag wins and the force pulls the entity back after. */
  private hold() {
    const line = this.line;
    if (!line || this.pinned.length === 0) {
      return;
    }
    // The normal points to the left of the direction.
    const nx = -line.dy;
    const ny = line.dx;
    let across = 0;
    let drift = 0;
    for (const body of this.pinned) {
      across += ((body.x ?? 0) - line.x) * nx + ((body.y ?? 0) - line.y) * ny;
      drift += (body.vx ?? 0) * nx + (body.vy ?? 0) * ny;
    }
    across /= this.pinned.length;
    drift /= this.pinned.length;
    line.x += across * nx;
    line.y += across * ny;
    for (const body of this.pinned) {
      const x = (body.x ?? 0) - line.x;
      const y = (body.y ?? 0) - line.y;
      const along = x * line.dx + y * line.dy;
      body.x = line.x + along * line.dx;
      body.y = line.y + along * line.dy;
      const speed = (body.vx ?? 0) * line.dx + (body.vy ?? 0) * line.dy;
      // Both share the sideways drift, so that they keep moving together.
      body.vx = speed * line.dx + drift * nx;
      body.vy = speed * line.dy + drift * ny;
    }
  }

  /** Picks the two entities with the most links (the earlier of two equally
   * busy ones, so the choice is stable) and, if pinning is wanted, holds them
   * to the line through where they are now. A line already held is kept when
   * `keep` says so, so that changing a weight or a fresh problem doesn't move it. */
  private pin(keep: LineKept) {
    if (this.pinning === 'free') {
      this.waiting = false;
      this.pinned = [];
      this.line = undefined;
      return;
    }
    this.pinned = [...this.bodies.entries()]
      .sort(([i, a], [j, b]) => b.degree - a.degree || i - j)
      .slice(0, 2)
      .map(([, body]) => body);
    const [a, b] = this.pinned;
    if (!a || !b) {
      // One entity, or none, has no line of its own to be held to.
      this.line = undefined;
      return;
    }
    if (keep === 'kept' && this.line) {
      return;
    }
    const dx = (b.x ?? 0) - (a.x ?? 0);
    const dy = (b.y ?? 0) - (a.y ?? 0);
    const length = Math.hypot(dx, dy);
    // Two on top of each other have no line between them: use the x axis.
    this.line = {
      x: a.x ?? 0,
      y: a.y ?? 0,
      dx: length > 0 ? dx / length : 1,
      dy: length > 0 ? dy / length : 0,
    };
  }

  /** Gives each force its weight. A link's strength is d3's default, 1 over
   * the fewer links of the two ends (or the greater, if tuned so), scaled by
   * the link's weight: a spring between two hubs is slack, so hubs don't drag
   * each other into a knot. */
  private weigh(forces: Forces) {
    this.simulation
      .force<ReturnType<typeof forceLink<Body, Spring>>>('link')
      ?.distance(forces.linkDistance)
      .strength((l) => {
        const { source: a, target: b } = l as { source: Body; target: Body };
        return (
          forces.linkStrength *
          linkStrength(
            linkWeight(l.weak),
            a.degree,
            b.degree,
            forces.linkDegreeScaling,
            forces.slackEnd,
          )
        );
      });
    this.simulation
      .force<ReturnType<typeof forceManyBody<Body>>>('charge')
      ?.strength(-forces.repulsion);
    this.simulation
      .force<ReturnType<typeof forceCollide<Body>>>('collide')
      ?.radius((n) => radius(n.degree) * forces.spacing);
    this.simulation
      .force<ReturnType<typeof forceX<Body>>>('x')
      ?.strength(forces.centring);
    this.simulation
      .force<ReturnType<typeof forceY<Body>>>('y')
      ?.strength(forces.centring);
  }

  /** Runs on new weights, and sets what is laid out moving again, so the
   * change can be seen; a layout with nothing to move is left still. */
  tune(forces: Forces) {
    const was = this.pinning;
    this.pinning = forces.hubPin;
    if (!(this.waiting && forces.hubPin === 'pinned')) {
      this.pin(was === 'pinned' ? 'kept' : 'fresh');
    }
    this.weigh(forces);
    if (this.bodies.length > 0) {
      this.release();
      this.simulation.alpha(0.5).restart();
    }
  }

  /** Holds an entity at a place, as a pointer holds it while dragging. */
  grab(index: number, x: number, y: number) {
    const body = this.body(index);
    if (body) {
      body.fx = x;
      body.fy = y;
      // Dragging one of the two takes it off its line for good: the line is
      // taken again, from where they end up, once the layout has settled.
      if (this.pinned.includes(body)) {
        this.waiting = true;
        this.dragging = true;
        this.line = undefined;
      }
    }
  }

  /** Lets go of one entity. */
  drop(index: number) {
    const body = this.body(index);
    if (body) {
      this.dragging = false;
      body.fx = null;
      body.fy = null;
    }
  }

  /** Sets everything moving and lets it all go, so the rest can untangle
   * around whatever is being dragged, until `cool`. */
  stir() {
    this.release();
    this.simulation.alphaTarget(STIRRED).restart();
  }

  /** Lets what `stir` set moving settle. */
  cool() {
    this.simulation.alphaTarget(0);
    // A layout stopped under the drag still has a line to take once it ends.
    if (this.waiting) {
      this.simulation.restart();
    }
  }

  stop() {
    this.simulation.stop();
  }

  /** How many entities there are, for tests. */
  get size() {
    return this.bodies.length;
  }

  /** The entity at `index`, if there is one. The index comes in a message, so
   * it is found by comparing, never used as a property name (`'__proto__'`
   * would be `Array.prototype`). A scan of a few thousand entities
   * once per pointer move costs microseconds. */
  private body(index: number): Body | undefined {
    return this.bodies.find((_, i) => i === index);
  }

  private release() {
    for (const body of this.bodies) {
      body.fx = null;
      body.fy = null;
    }
  }

  private send(state: State) {
    const position = new Float64Array(2 * this.bodies.length);
    for (const [i, body] of this.bodies.entries()) {
      position[2 * i] = body.x ?? 0;
      position[2 * i + 1] = body.y ?? 0;
    }
    this.report({
      generation: this.generation,
      position,
      alpha: this.simulation.alpha(),
      state,
    });
  }

  /** Carries out a command: what a worker does with each message. */
  run(command: Command) {
    switch (command.kind) {
      case 'set': {
        this.set(command.generation, command.problem, command.heat);
        break;
      }
      case 'grab': {
        this.grab(command.index, command.x, command.y);
        break;
      }
      case 'drop': {
        this.drop(command.index);
        break;
      }
      case 'tune': {
        this.tune(command.forces);
        break;
      }
      case 'stir': {
        this.stir();
        break;
      }
      case 'cool': {
        this.cool();
        break;
      }
      case 'stop': {
        this.stop();
        break;
      }
    }
  }
}
