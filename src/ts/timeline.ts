import type { TimelineEvent } from "./game";

export const ZOOM_SPANS = [10, 20, 30, 60, 120, 300, 600, 1200, 1800, 3600];

const TICK_STEPS = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800];

export function pickTickStep(span: number, maxTicks = 10): number {
    return TICK_STEPS.find((step) => span / step <= maxTicks) ?? TICK_STEPS.at(-1)!;
}

export function clampRange(start: number, end: number, duration: number, minLength: number): [number, number] {
    if (duration <= minLength) return [0, Math.max(0, duration)];
    let from = Math.min(Math.max(0, start), duration - minLength);
    let to = Math.min(Math.max(end, from + minLength), duration);
    if (to - from < minLength) from = to - minLength;
    from = Math.max(0, from);
    to = Math.max(to, from + minLength);
    return [from, to];
}

export function groupEvents(events: TimelineEvent[], duration: number, width: number, gapPx: number): TimelineEvent[][] {
    if (duration <= 0 || width <= 0) return [];
    const sorted = events.toSorted((a, b) => a.time - b.time);
    const groups: TimelineEvent[][] = [];
    let anchor = -Infinity;
    for (const event of sorted) {
        const x = (event.time / duration) * width;
        const current = groups.at(-1);
        if (current && x - anchor < gapPx) {
            current.push(event);
        } else {
            groups.push([event]);
            anchor = x;
        }
    }
    return groups;
}
