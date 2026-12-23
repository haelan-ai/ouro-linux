// SPDX-License-Identifier: MPL-2.0

// Reading from the node again as it changes, for a screen's parts.
import { useEffect, useState } from "react";

/** At most this often: a measurement can change many times a second. */
export const EVERY = 3_000;

/** Reads `read` now and each time `changed` moves; keeps the last answer while reading again. */
export function useRead<T>(read: () => Promise<T>, changed: number, node: string): [T | null, string | null] {
  const [found, setFound] = useState<T | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    read().then((answer) => { setFound(answer); setFailed(null); }).catch((err) => setFailed(String(err)));
  }, [node, changed]);
  return [found, failed];
}
