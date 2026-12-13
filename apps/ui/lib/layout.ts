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

import { DEFAULT_FORCES, type Forces } from './graph-forces';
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

type Spring = SimulationLinkDatum<Body> & { weak: boolean };

/** How hot a drag keeps the layout, so the rest untangles around the node. */
const STIRRED = 0.2;

export class Layout {
  private readonly simulation: Simulation<Body, Spring>;
  private bodies: Body[] = [];
  private generation = 0;

  constructor(private readonly report: (frame: Frame) => void) {
    this.simulation = forceSimulation<Body>()
      // A link names its ends by index, which is d3's default.
      .force('link', forceLink<Body, Spring>())
      .force('charge', forceManyBody<Body>())
      .force('collide', forceCollide<Body>())
      // Loose islands drift towards the middle rather than away for good.
      .force('x', forceX<Body>())
      .force('y', forceY<Body>())
      .stop();
    this.weigh(DEFAULT_FORCES);
    this.simulation.on('tick', () => {
      this.send('running');
    });
    this.simulation.on('end', () => {
      this.simulation.stop();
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
    }
  }

  /** Lets go of one entity. */
  drop(index: number) {
    const body = this.body(index);
    if (body) {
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
