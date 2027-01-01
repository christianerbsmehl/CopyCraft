import { expect, test } from "@playwright/test";

import { FLOOR, Sparks } from "../src/disc/sparks";

/** Always the same chance. */
const chance = () => {
  let state = 7;
  return () => (state = (state * 16_807) % 2_147_483_647) / 2_147_483_647;
};

test("sparks rise, fall to the floor, bounce and go out", () => {
  const sparks = new Sparks(chance());
  sparks.burst(0.7, 0, 40);
  const first = [...sparks.list];
  expect(first).toHaveLength(40);
  let bounced = false;
  let highest = 0;
  for (let frame = 0; frame < 30; frame++) {
    sparks.step(1 / 60);
    highest = Math.min(highest, ...first.map((spark) => spark.y));
  }
  expect(highest).toBeLessThan(-0.1);
  for (let frame = 0; frame < 90; frame++) {
    sparks.step(1 / 60);
    for (const spark of sparks.list) {
      expect(spark.y).toBeLessThanOrEqual(FLOOR);
      bounced ||= spark.landed && spark.dy < 0;
    }
  }
  expect(bounced).toBe(true);
  expect(first.filter((spark) => spark.landed).length).toBeGreaterThan(20);
  for (let frame = 0; frame < 60; frame++) sparks.step(1 / 60);
  expect(sparks.list).toEqual([]);
});

test("a long scratch does not flood the picture", () => {
  const sparks = new Sparks(chance());
  for (let frame = 0; frame < 600; frame++) {
    sparks.stream(0.5, 0, 1 / 60);
    sparks.burst(0.5, 0, 30);
    sparks.step(1 / 60);
    expect(sparks.list.length).toBeLessThanOrEqual(320);
  }
});
