// SPDX-License-Identifier: MPL-2.0

import type { ReactNode } from "react";

/** A small label; `met` colors it as a condition that holds or not. */
export function Chip({ children, met, title }: { children: ReactNode; met?: boolean; title?: string }) {
  const tone = met === undefined ? "" : met ? " met" : " unmet";
  return <span className={`chip${tone}`} title={title}>{children}</span>;
}
