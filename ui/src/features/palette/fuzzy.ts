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
      const own = 1 + (i === 0 || BOUNDARY.has(t.charAt(i - 1)) ? 8 : 0);
      if (qi === 0) {
        next[i] = own;
        continue;
      }
      let score = -Infinity;
      for (let j = 0; j < i; j++) {
        const prev = best[j] ?? -Infinity;
        if (prev === -Infinity) continue;
        score = Math.max(score, prev + own + (i === j + 1 ? 5 : -0.25 * Math.min(i - j - 1, 8)));
      }
      next[i] = score;
    }
    best = next;
  }
  const top = Math.max(-Infinity, ...best);
  // Shorter text wins ties.
  return q.length && top === -Infinity ? null : (q.length ? top : 0) - t.length * 0.001;
}
