import { describe, expect, test } from "bun:test";

import { checkState, keepOnly, toggleAll } from "./selection";

describe("bulk selection", () => {
    test("reports whether a group is fully, partly or not selected", () => {
        expect(checkState(["a", "b"], new Set(["a", "b", "c"]))).toBe("all");
        expect(checkState(["a", "b"], new Set(["a"]))).toBe("some");
        expect(checkState(["a", "b"], new Set())).toBe("none");
        expect(checkState([], new Set(["a"]))).toBe("none");
    });

    test("selects a whole group, or clears it when it is already fully selected", () => {
        const selected = new Set(["a"]);
        toggleAll(["a", "b"], selected);
        expect([...selected].toSorted()).toEqual(["a", "b"]);
        toggleAll(["a", "b"], selected);
        expect([...selected]).toEqual([]);
    });

    test("drops videos that are no longer shown", () => {
        const selected = new Set(["a", "b", "c"]);
        keepOnly(["b"], selected);
        expect([...selected]).toEqual(["b"]);
    });
});
