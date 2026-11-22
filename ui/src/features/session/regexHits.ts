/** At most this many marks per rule per row. */
const MAX_HITS = 32;
const cache = new Map<string, RegExp>();

/** Each row's matches of one /pattern/ as [start, length] string offsets. Runs in the regex worker (it can be stopped
 * there); an empty match moves the scan on rather than ending it. */
export function regexHits(source: string, flags: string, rows: readonly string[]): [number, number][][] {
  const key = `${flags}/${source}`;
  let re = cache.get(key);
  if (!re) {
    re = new RegExp(source, `${flags}g`);
    cache.set(key, re);
  }
  return rows.map((text) => {
    const hits: [number, number][] = [];
    re.lastIndex = 0;
    for (let m = re.exec(text); m && hits.length < MAX_HITS; m = re.exec(text)) {
      if (m[0]) hits.push([m.index, m[0].length]);
      else re.lastIndex++;
    }
    return hits;
  });
}
