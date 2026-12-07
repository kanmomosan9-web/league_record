import { describe, expect, test } from "bun:test";

import type { TimelineEvent } from "./game";
import { clampRange, groupEvents, pickTickStep } from "./timeline";

const event = (time: number): TimelineEvent => ({ time, kind: "kill", label: "キル" });

describe("timeline helpers", () => {
    test("keeps clip ranges inside the video and at least the minimum length", () => {
        expect(clampRange(10, 25, 100, 0.5)).toEqual([10, 25]);
        expect(clampRange(95, 110, 100, 0.5)).toEqual([95, 100]);
        expect(clampRange(-3, 5, 100, 0.5)).toEqual([0, 5]);
        expect(clampRange(100, 100, 100, 0.5)).toEqual([99.5, 100]);
        expect(clampRange(20, 20, 100, 0.5)).toEqual([20, 20.5]);
        expect(clampRange(0, 5, 0.3, 0.5)).toEqual([0, 0.3]);
    });

    test("groups markers that would overlap on screen", () => {
        const groups = groupEvents([event(10), event(11), event(50), event(12)], 100, 1000, 30);
        expect(groups.map((group) => group.map((item) => item.time))).toEqual([[10, 11, 12], [50]]);
        expect(groupEvents([event(10)], 0, 1000, 30)).toEqual([]);
    });

    test("chooses readable tick spacing", () => {
        expect(pickTickStep(10)).toBe(1);
        expect(pickTickStep(60)).toBe(10);
        expect(pickTickStep(600)).toBe(60);
        expect(pickTickStep(100000)).toBe(1800);
    });
});

import { daysLeft } from "./trash";

describe("trash", () => {
    test("counts whole days left before the video is deleted for good", () => {
        const now = 1_000_000;
        expect(daysLeft(now + 86_400_000 * 30, now)).toBe(30);
        expect(daysLeft(now + 1, now)).toBe(1);
        expect(daysLeft(now - 5, now)).toBe(0);
    });
});
