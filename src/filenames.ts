export interface NamingItem {
  id: number;
  kind: "sheet" | "view";
  number?: string;
  name: string;
  section?: string;
  rev?: string;
  revision?: string;
  paper?: string;
  link?: string;
}

export interface ScheduleNamingItem {
  id: number;
  name: string;
}

export interface NamingContext {
  now?: Date;
  format?: string;
  document?: string;
  projectNumber?: string;
  projectName?: string;
}

export interface ResolvedNamesResult {
  /** Final stems (without file extension) in the same order as input items. */
  names: string[];
  /** Count of items that received a collision suffix (_2, _3, ...). */
  renamedCount: number;
  /** Input indices that received a collision suffix. */
  renamedIndices: Set<number>;
}

const TOKEN_RX = /\{([^{}]+)\}/g;
const NAT_CHUNK_RX = /(\d+|\D+)/g;
// Windows Path.GetInvalidFileNameChars(): ASCII 0x00..0x1F plus \ / : * ? " < > |
// eslint-disable-next-line no-control-regex
const INVALID_WIN_FILE_CHARS_RX = /[\x00-\x1f\\/:*?"<>|]/g;

const TRANSLIT_MAP: Record<string, string> = {
  А: "A", Б: "B", В: "V", Г: "G", Д: "D", Е: "E", Ё: "Yo",
  Ж: "Zh", З: "Z", И: "I", Й: "Y", К: "K", Л: "L", М: "M",
  Н: "N", О: "O", П: "P", Р: "R", С: "S", Т: "T", У: "U",
  Ф: "F", Х: "Kh", Ц: "Ts", Ч: "Ch", Ш: "Sh", Щ: "Shch",
  Ъ: "", Ы: "Y", Ь: "", Э: "E", Ю: "Yu", Я: "Ya",
  а: "a", б: "b", в: "v", г: "g", д: "d", е: "e", ё: "yo",
  ж: "zh", з: "z", и: "i", й: "y", к: "k", л: "l", м: "m",
  н: "n", о: "o", п: "p", р: "r", с: "s", т: "t", у: "u",
  ф: "f", х: "kh", ц: "ts", ч: "ch", ш: "sh", щ: "shch",
  ъ: "", ы: "y", ь: "", э: "e", ю: "yu", я: "ya",
};

export function translit(input: string): string {
  let out = "";
  for (const ch of input) {
    const mapped = TRANSLIT_MAP[ch];
    out += mapped !== undefined ? mapped : ch;
  }
  return out;
}

/**
 * Matches PlotExporter.SanitizeFileName in revit-bridge/PlotExporter.cs:
 * trim; transliterate if enabled; replace invalid Windows file name chars with repl;
 * whitespace to "_"; collapse repeated "_"; trim "_", "." and spaces; empty -> "export".
 */
export function sanitizeFileName(raw: string, transliterate = false, repl = "_"): string {
  let s = (raw ?? "").trim();
  if (transliterate) {
    s = translit(s);
  }
  s = s.replace(INVALID_WIN_FILE_CHARS_RX, repl);
  s = s.replace(/\s+/g, "_");
  s = s.replace(/_{2,}/g, "_");
  s = s.replace(/^[_.\s]+|[_.\s]+$/g, "");
  return s.length === 0 ? "export" : s;
}

/**
 * Matches sanitize_name in src-tauri/src/schedules.rs:
 * trims input, replaces each invalid char or whitespace with "_" (without collapsing),
 * trims "_", ".", and spaces, falls back to "schedule". Ignores transliteration.
 */
export function sanitizeScheduleName(raw: string): string {
  let out = "";
  for (const ch of (raw ?? "").trim()) {
    if ('\\/:*?"<>|'.includes(ch) || /\s/.test(ch)) {
      out += "_";
    } else {
      out += ch;
    }
  }
  const clean = out.replace(/^[_.\s]+|[_.\s]+$/g, "");
  return clean.length === 0 ? "schedule" : clean;
}

/**
 * Matches PlotExporter.NaturalCompare in revit-bridge/PlotExporter.cs:
 * digit chunks compared numerically, non-digit chunks compared ordinal case-insensitively.
 */
export function naturalCompare(a: string, b: string): number {
  const ca = (a ?? "").match(NAT_CHUNK_RX) ?? [];
  const cb = (b ?? "").match(NAT_CHUNK_RX) ?? [];
  const len = Math.min(ca.length, cb.length);
  for (let i = 0; i < len; i++) {
    const sa = ca[i];
    const sb = cb[i];
    if (/^\d+$/.test(sa) && /^\d+$/.test(sb)) {
      const na = BigInt(sa);
      const nb = BigInt(sb);
      if (na !== nb) return na < nb ? -1 : 1;
    } else {
      const la = sa.toLowerCase();
      const lb = sb.toLowerCase();
      if (la !== lb) return la < lb ? -1 : 1;
    }
  }
  return ca.length - cb.length;
}

function formatDateParts(now: Date): { ymd: string; yyyy: string; mm: string; dd: string } {
  const yyyy = String(now.getFullYear()).padStart(4, "0");
  const mm = String(now.getMonth() + 1).padStart(2, "0");
  const dd = String(now.getDate()).padStart(2, "0");
  return { ymd: `${yyyy}-${mm}-${dd}`, yyyy, mm, dd };
}

function resolveToken(
  item: NamingItem,
  fullMatch: string,
  rawKey: string,
  context: NamingContext | undefined,
  dateParts: { ymd: string; yyyy: string; mm: string; dd: string }
): string {
  const key = rawKey.trim().toLowerCase();

  // Global tokens (PlotExporter.TryResolveGlobal)
  switch (key) {
    case "yyyy-mm-dd":
    case "date":
      return dateParts.ymd;
    case "yyyy":
      return dateParts.yyyy;
    case "mm":
      return dateParts.mm;
    case "dd":
      return dateParts.dd;
    case "format":
      return context?.format !== undefined ? context.format : fullMatch;
    case "document":
    case "doc": {
      const linkDoc = (item.link ?? "").trim();
      if (linkDoc) return linkDoc;
      return context?.document !== undefined ? context.document : fullMatch;
    }
    case "project":
    case "project number":
    case "project_number":
      return context?.projectNumber !== undefined ? context.projectNumber : fullMatch;
    case "project name":
    case "project_name":
      return context?.projectName !== undefined ? context.projectName : fullMatch;
  }

  // Item tokens (PlotExporter.ResolveTokenValue)
  switch (key) {
    case "number":
    case "sheet number":
    case "sheet_number":
      return item.kind === "sheet" ? (item.number ?? "") : (item.name ?? "");
    case "name":
    case "sheet name":
    case "sheet_name":
    case "view name":
      return item.name ?? "";
    case "section":
      return item.kind === "sheet" ? (item.section ?? "") : "";
    case "rev":
    case "revision":
    case "current revision":
      return item.kind === "sheet" ? (item.rev ?? item.revision ?? "") : "";
    case "paper":
    case "paper_format":
      if (item.paper !== undefined) return item.paper;
      return item.kind === "view" ? "Auto" : "";
  }

  // Unknown tokens (e.g. Revit element/titleblock parameters) stay visible as entered
  return fullMatch;
}

export function renderItemStem(
  item: NamingItem,
  template: string,
  transliterate: boolean,
  context?: NamingContext
): string {
  const now = context?.now ?? new Date();
  const dateParts = formatDateParts(now);
  const tpl = template ?? "{Number}_{Name}";
  const expanded = tpl.replace(TOKEN_RX, (full, inner: string) =>
    resolveToken(item, full, inner, context, dateParts)
  );
  return sanitizeFileName(expanded, transliterate);
}

function compareNamingItems(a: NamingItem, b: NamingItem): number {
  const keyA = a.kind === "sheet" ? (a.number ?? "") : (a.name ?? "");
  const keyB = b.kind === "sheet" ? (b.number ?? "") : (b.name ?? "");
  const byKey = naturalCompare(keyA, keyB);
  if (byKey !== 0) return byKey;

  const linkA = (a.link ?? "").trim();
  const linkB = (b.link ?? "").trim();
  const linkedA = linkA.length > 0 ? 1 : 0;
  const linkedB = linkB.length > 0 ? 1 : 0;
  if (linkedA !== linkedB) return linkedA - linkedB;

  if (linkA.length > 0 && linkB.length > 0) {
    const byLink = naturalCompare(linkA, linkB);
    if (byLink !== 0) return byLink;
    if (linkA !== linkB) return linkA < linkB ? -1 : 1;
  }

  return a.id - b.id;
}

/**
 * Assigns final deduplicated file stems to selected sheet/view items.
 * Names are assigned in deterministic sort order, and returned in the original order of `items`.
 */
export function resolveFileNames(
  items: readonly NamingItem[],
  template: string,
  transliterate: boolean,
  context?: NamingContext
): ResolvedNamesResult {
  const now = context?.now ?? new Date();
  const ctx: NamingContext = { ...context, now };

  const order = items.map((item, index) => ({ item, index }));
  order.sort((a, b) => compareNamingItems(a.item, b.item));

  const used = new Set<string>();
  const names = new Array<string>(items.length);
  const renamedIndices = new Set<number>();

  for (const { item, index } of order) {
    const base = renderItemStem(item, template, transliterate, ctx);
    let candidate = base;
    let suffix = 2;
    while (used.has(candidate.toLowerCase())) {
      candidate = `${base}_${suffix}`;
      suffix++;
    }
    used.add(candidate.toLowerCase());
    names[index] = candidate;
    if (candidate !== base) {
      renamedIndices.add(index);
    }
  }

  return { names, renamedCount: renamedIndices.size, renamedIndices };
}

/**
 * Assigns final deduplicated file stems to selected schedules in ascending id order.
 * Matches Rust exporter rules (ignores transliteration, uses sanitizeScheduleName).
 */
export function resolveScheduleNames(
  items: readonly ScheduleNamingItem[]
): ResolvedNamesResult {
  const order = items.map((item, index) => ({ item, index }));
  order.sort((a, b) => a.item.id - b.item.id);

  const used = new Set<string>();
  const names = new Array<string>(items.length);
  const renamedIndices = new Set<number>();

  for (const { item, index } of order) {
    const base = sanitizeScheduleName(item.name);
    let candidate = base;
    let suffix = 2;
    while (used.has(candidate.toLowerCase())) {
      candidate = `${base}_${suffix}`;
      suffix++;
    }
    used.add(candidate.toLowerCase());
    names[index] = candidate;
    if (candidate !== base) {
      renamedIndices.add(index);
    }
  }

  return { names, renamedCount: renamedIndices.size, renamedIndices };
}
