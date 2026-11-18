const BOUNDARY = new Set([" ", "/", "-", "_", ".", "@"]);

/** Case-insensitive subsequence score of the best alignment, higher is better; null when `query` is not a subsequence. */
export function fuzzy(query: string, text: string): number | null {
  const q = query.toLowerCase(),
    t = text.toLowerCase();
  // best[i]: best score with the current query char matched at text index i (-Infinity if impossible).
  let best: number[] = [];
  for (let qi = 0; qi < q.length; qi++) {
    const next: number[] = [];
    for (let i = 0; i < t.length; i++) {
      next[i] = -Infinity;
      if (t[i] !== q[qi]) continue;
      const own = 1 + (i === 0 || BOUNDARY.has(t[i - 1]) ? 8 : 0);
      if (qi === 0) {
        next[i] = own;
        continue;
      }
      for (let j = 0; j < i; j++) {
        if (best[j] === -Infinity) continue;
        next[i] = Math.max(next[i], best[j] + own + (i === j + 1 ? 5 : -0.25 * Math.min(i - j - 1, 8)));
      }
    }
    best = next;
  }
  const top = Math.max(-Infinity, ...best);
  // Shorter text wins ties.
  return q.length && top === -Infinity ? null : (q.length ? top : 0) - t.length * 0.001;
}
