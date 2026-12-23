// SPDX-License-Identifier: MPL-2.0

// A shown field of a record, drawn as its schema marks it.
import type { Field as FieldShape, Shown } from "./api";
import { Chip } from "./Chip";

/** A yes or no value that says no. */
const NO = ["0", "false", "no"];

/** Whether a yes or no field says yes. */
export const yes = (shown: Shown | undefined) => !!shown?.plain && !NO.includes(shown.value);

/** A yes or no as its name, or "not" and its name when it says no, so the words never say the opposite of the value. */
const plainly = (shown: Shown) => (yes(shown) ? shown.called : `not ${shown.called}`);

/** A shown field: its name and its value, green or red if its schema judges it. */
export function Field({ shown }: { shown: Shown }) {
  if (shown.judged === null) return <Chip>{shown.called} {shown.value}</Chip>;
  return <Chip met={shown.judged}>{shown.plain ? plainly(shown) : `${shown.called} ${shown.value}`}</Chip>;
}

/** The value alone of a field its schema judges: good, bad, or neither yet. One of its schema's choices reads as
 *  words. */
export function Standing({ field, shown }: { field: FieldShape; shown: Shown | undefined }) {
  const said = !shown ? "—" : shown.plain ? plainly(shown)
    : field.choices.includes(shown.value) ? shown.value.replace(/-/g, " ") : shown.value;
  if (!shown || shown.judged === null) return <span className="chip wait">{said}</span>;
  return <Chip met={shown.judged}>{said}</Chip>;
}
