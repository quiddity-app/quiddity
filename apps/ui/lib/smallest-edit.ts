const isHighSurrogate = (s: string, i: number) => {
  const c = s.charCodeAt(i);
  return c >= 0xd8_00 && c <= 0xdb_ff;
};

/** The smallest edit that turns `from` into `to`. */
export function smallestEdit(from: string, to: string) {
  let start = 0;
  while (
    start < from.length &&
    start < to.length &&
    from[start] === to[start]
  ) {
    start++;
  }
  if (start > 0 && isHighSurrogate(from, start - 1)) {
    start--;
  }
  let endFrom = from.length;
  let endTo = to.length;
  while (
    endFrom > start &&
    endTo > start &&
    from[endFrom - 1] === to[endTo - 1]
  ) {
    endFrom--;
    endTo--;
  }
  if (
    endFrom < from.length &&
    endFrom > 0 &&
    isHighSurrogate(from, endFrom - 1)
  ) {
    endFrom++;
    endTo++;
  }
  return { from: start, to: endFrom, insert: to.slice(start, endTo) };
}
