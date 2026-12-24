const format = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'short',
});

/** A time in seconds since the Unix epoch, in the reader's way of writing one. */
export function When({ seconds }: Readonly<{ seconds: number | null }>) {
  if (seconds === null) {
    return null;
  }
  const date = new Date(seconds * 1000);
  return <time dateTime={date.toISOString()}>{format.format(date)}</time>;
}
