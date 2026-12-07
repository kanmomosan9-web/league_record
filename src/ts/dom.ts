type Attrs = Record<string, string | number | boolean | null | undefined>;
type Child = Node | string | null | undefined | false;

export function el<K extends keyof HTMLElementTagNameMap>(
    tag: K,
    attrs: Attrs = {},
    children: Child[] = [],
): HTMLElementTagNameMap[K] {
    const element = document.createElement(tag);
    for (const [key, value] of Object.entries(attrs)) {
        if (value === null || value === undefined || value === false) continue;
        if (key === "class") element.className = String(value);
        else if (key === "text") element.textContent = String(value);
        else element.setAttribute(key, value === true ? "" : String(value));
    }
    for (const child of children) {
        if (child === null || child === undefined || child === false) continue;
        element.append(child);
    }
    return element;
}

export function byId<T extends HTMLElement = HTMLElement>(id: string): T {
    const element = document.getElementById(id);
    if (!element) throw new Error(`missing element #${id}`);
    return element as T;
}

const SVG_NS = "http://www.w3.org/2000/svg";

export function icon(paths: string, size = 16, fill = "none"): SVGSVGElement {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("width", String(size));
    svg.setAttribute("height", String(size));
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("fill", fill);
    svg.setAttribute("stroke", fill === "none" ? "currentColor" : "none");
    svg.setAttribute("stroke-width", "2");
    svg.setAttribute("aria-hidden", "true");
    svg.innerHTML = paths;
    return svg;
}

export const ICONS = {
    star: '<polygon points="12 2 15 9 22 9 16.5 14 18.5 21 12 17 5.5 21 7.5 14 2 9 9 9"></polygon>',
    trash: '<polyline points="3 6 5 6 21 6"></polyline><path d="M19 6l-1 14H6L5 6"></path><path d="M10 11v6M14 11v6"></path>',
    play: '<polygon points="7 4 20 12 7 20"></polygon>',
    pause: '<rect x="6" y="4" width="4" height="16"></rect><rect x="14" y="4" width="4" height="16"></rect>',
    speaker: '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19"></polygon><path d="M15.5 8.5a5 5 0 0 1 0 7"></path>',
    muted: '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19"></polygon><line x1="22" y1="9" x2="16" y2="15"></line><line x1="16" y1="9" x2="22" y2="15"></line>',
    kill: '<path d="M14.5 17.5 3 6V3h3l11.5 11.5"></path><path d="m13 19 6-6"></path><path d="m16 16 4 4"></path><path d="m19 21 2-2"></path>',
    assist: '<path d="M7 11V7a2 2 0 0 1 4 0v4"></path><path d="M11 10V5a2 2 0 0 1 4 0v5"></path><path d="M15 10V7a2 2 0 0 1 4 0v6a7 7 0 0 1-7 7h-1a6 6 0 0 1-5-3l-2.6-4.4a2 2 0 0 1 3.4-2L7 13"></path>',
    death: '<path d="M12 3a8 8 0 0 0-8 8c0 2.4 1 4.5 3 6v3h10v-3c2-1.5 3-3.6 3-6a8 8 0 0 0-8-8z"></path><circle cx="9" cy="11" r="1.6"></circle><circle cx="15" cy="11" r="1.6"></circle><path d="M10 20v-2M14 20v-2"></path>',
    objective: '<path d="M12 2c1 3 4 4 4 8a4 4 0 0 1-8 0c0-2 1-3 1-3s-3 1-3 5a6 6 0 0 0 12 0c0-5-3-8-6-10z"></path>',
    structure: '<path d="M5 21V8l2-2V3h3v2h4V3h3v3l2 2v13z"></path><path d="M10 21v-4a2 2 0 0 1 4 0v4"></path>',
    mark: '<path d="M5 21V4"></path><path d="M5 4h11l-2 4 2 4H5"></path>',
    scissors: '<circle cx="6" cy="6" r="3"></circle><circle cx="6" cy="18" r="3"></circle><line x1="20" y1="4" x2="8.1" y2="15.9"></line><line x1="14.5" y1="14.5" x2="20" y2="20"></line><line x1="8.1" y1="8.1" x2="12" y2="12"></line>',
};

export function formatTime(seconds: number): string {
    if (!Number.isFinite(seconds) || seconds < 0) seconds = 0;
    const total = Math.floor(seconds);
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const ss = String(s).padStart(2, "0");
    return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

const WEEKDAYS = ["日", "月", "火", "水", "木", "金", "土"];

export function dateLabel(time: number): string {
    const date = new Date(time);
    const today = new Date();
    const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const diffDays = Math.round((startOf(today) - startOf(date)) / 86_400_000);
    if (diffDays === 0) return "今日";
    if (diffDays === 1) return "昨日";
    const base = `${date.getMonth() + 1}月${date.getDate()}日（${WEEKDAYS[date.getDay()]}）`;
    return date.getFullYear() === today.getFullYear() ? base : `${date.getFullYear()}年${base}`;
}

export function clockLabel(time: number): string {
    const date = new Date(time);
    return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}
