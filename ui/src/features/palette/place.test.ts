import { expect, it } from "vitest";
import { placePalette } from "./place";

const pill = { left: 960.4, top: 6, width: 250, height: 28 };

it("rests centred on the pill, 6 px under it, on whole pixels, and grows from the pill's rect", () => {
  // Centre 1085.4 - 280 = 805.4 → 805; top 34 + 6.
  expect(placePalette(pill, 1400, false)).toEqual({
    left: 805,
    top: 40,
    width: 560,
    grow: { dx: 155, dy: -34, w: 250, h: 28 },
  });
});

it("keeps 16 px from the window edges, and narrows with the window", () => {
  expect(placePalette({ ...pill, left: 1180 }, 1400, false)?.left).toBe(1400 - 16 - 560);
  expect(placePalette({ ...pill, left: 0 }, 1400, false)?.left).toBe(16);
  expect(placePalette({ left: 400, top: 6, width: 170, height: 28 }, 500, false)).toMatchObject({
    left: 16,
    width: 468,
  });
});

it("reduced motion: the same resting place, but no growth (a fade only)", () => {
  expect(placePalette(pill, 1400, true)).toEqual({ left: 805, top: 40, width: 560, grow: null });
});

it("without a laid-out pill there is nothing to grow from: the stylesheet's own place", () => {
  expect(placePalette(null, 1400, false)).toBeNull();
  expect(placePalette({ left: 0, top: 0, width: 0, height: 0 }, 1400, false)).toBeNull();
});
