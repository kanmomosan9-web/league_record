export type CheckState = "all" | "some" | "none";

export function checkState(ids: string[], selected: ReadonlySet<string>): CheckState {
    if (ids.length === 0) return "none";
    const count = ids.filter((id) => selected.has(id)).length;
    if (count === 0) return "none";
    return count === ids.length ? "all" : "some";
}

export function toggleAll(ids: string[], selected: Set<string>): void {
    if (checkState(ids, selected) === "all") {
        for (const id of ids) selected.delete(id);
    } else {
        for (const id of ids) selected.add(id);
    }
}

export function keepOnly(ids: string[], selected: Set<string>): void {
    const visible = new Set(ids);
    for (const id of selected) {
        if (!visible.has(id)) selected.delete(id);
    }
}
