/** Sizes and speeds are shares of half the picture, so sparks look the same at any size. */
const GRAVITY = 2.6;
/** The lower edge of the picture, where sparks land. */
export const FLOOR = 0.985;
const MOST = 320;
/** Sparks a second while the laser is on a damaged place. */
const RATE = 110;
/** Speed that is left after hitting the floor. */
const BOUNCE = 0.38;
const TRAIL = 0.035;
/** Sparks for an error that was just reported. */
export const BURST = 36;

export interface Spark {
  x: number;
  y: number;
  dx: number;
  dy: number;
  /** Seconds left, and how many there were. */
  life: number;
  full: number;
  width: number;
  landed: boolean;
}

/**
 * Sparks that fly off where the laser meets damage, fall to the floor, bounce and go out. Only for
 * the eye: where they start is what the engine reports, their way is chance.
 */
export class Sparks {
  list: Spark[] = [];
  private due = 0;

  constructor(private readonly random: () => number = Math.random) {}

  /** `count` sparks at once. The middle of the picture is 0, 0. */
  burst(x: number, y: number, count: number) {
    for (; count > 0 && this.list.length < MOST; count--) {
      // Mostly upwards, a little more towards the middle than to the near edge.
      const way = -Math.PI * (0.5 + 0.12 + (this.random() - 0.5) * 0.95);
      const speed = 0.35 + this.random() ** 2 * 1.35;
      const full = 0.9 + this.random() * 1.1;
      this.add(x, y, speed * Math.cos(way), speed * Math.sin(way), full, 0.005 + this.random() * 0.006);
    }
  }

  /** The steady stream of `seconds` on a damaged place. */
  stream(x: number, y: number, seconds: number) {
    this.due += seconds * RATE;
    const now = Math.floor(this.due);
    this.due -= now;
    this.burst(x, y, now);
  }

  step(seconds: number) {
    // A copy, because the loop adds new sparks.
    // oxlint-disable-next-line unicorn/no-useless-spread
    for (const spark of [...this.list]) {
      spark.life -= seconds;
      spark.dy += GRAVITY * seconds;
      spark.x += spark.dx * seconds;
      spark.y += spark.dy * seconds;
      if (spark.y < FLOOR || spark.dy <= 0) continue;
      spark.y = FLOOR;
      // A hard landing throws off smaller ones.
      if (!spark.landed && spark.dy > 1.2 && this.random() < 0.45) {
        for (const side of [-1, 1]) {
          const dx = spark.dx * 0.4 + side * (0.1 + this.random() * 0.3);
          this.add(spark.x, FLOOR, dx, -0.25 - this.random() * 0.45, 0.45, spark.width * 0.6);
          this.list.at(-1)!.landed = true;
        }
      }
      spark.landed = true;
      spark.dy *= -BOUNCE;
      spark.dx *= 0.6;
      if (spark.dy > -0.12) spark.dy = 0;
    }
    this.list = this.list.filter((spark) => spark.life > 0);
  }

  /** Expects the middle of the picture at 0, 0. */
  draw(screen: CanvasRenderingContext2D, half: number, dark: boolean) {
    screen.save();
    screen.lineCap = "round";
    // Light adds up. On a bright picture that would only bleach.
    if (dark) screen.globalCompositeOperation = "lighter";
    for (const spark of this.list) {
      const left = spark.life / spark.full;
      const colour = heat(left, dark);
      const [x, y] = [spark.x * half, spark.y * half];
      screen.strokeStyle = colour;
      const line = (width: number, alpha: number) => {
        screen.globalAlpha = alpha * Math.min(1, left * 3);
        screen.lineWidth = width * half;
        screen.beginPath();
        screen.moveTo(x - spark.dx * TRAIL * half, y - spark.dy * TRAIL * half);
        screen.lineTo(x, y);
        screen.stroke();
      };
      line(spark.width * 3.5, dark ? 0.22 : 0.15);
      line(spark.width, 1);
    }
    screen.restore();
  }

  private add(x: number, y: number, dx: number, dy: number, full: number, width: number) {
    if (this.list.length < MOST) this.list.push({ x, y, dx, dy, life: full, full, width, landed: false });
  }
}

/** From white-hot over yellow to red, as metal cools down. */
function heat(left: number, dark: boolean) {
  const hue = 8 + 44 * left;
  const light = dark ? 52 + 43 * left ** 2 : 38 + 12 * left;
  return `hsl(${hue} 100% ${light}%)`;
}
