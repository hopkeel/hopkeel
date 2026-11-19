import { useEffect, useState } from "react";

/** The time in seconds, re-read every 30 s: enough for "up 2h 14m". */
export function useNowSecs() {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), 30_000);
    return () => clearInterval(t);
  }, []);
  return now;
}
