alias:: [day, anniversary]

- A recurring day is a property value that belongs to a day of the year rather than to one date: a birthday, a feast, a wedding anniversary. Its [[Journal]] is every year's page for that day. [[Properties]]
- Two value types
	- `##value-type(day)` holds a day with no year, such as `1st March`.
	- `##value-type(anniversary)` holds a full date, `1984-03-01` or `[[1984-03-01]]`, as `date` does (the linked form needs that day's journal to exist, so the plain date is the one to write), and recurs on its day and month. It is for when you know the year (someone's birth) but want the day every year. Its date shows as a link to that day's journal, as a `date`'s does.
	- A list holds any number of either. [[Built-in properties]]
	- A property that could be either is a union, `##value-type(day | anniversary)`: `birthday:: 1st March` and `birthday:: 1984-03-01` are both fine, and each gets the backlinks of its own type. With `##value-type(boolean | day | anniversary)`, `died:: no` is a boolean too. [[Properties]]
- Reading a day
	- It is shown as `1st March` however it was written. Any unambiguous spelling is read: `March 1`, `1st Mar`, `1/Mar`, `Mar-1`, `1st of March` or `--03-01`, in any case.
	- The month has to be a name, so `1/3` is flagged rather than guessed, since it is the 1st of March or the 3rd of January. So is a day the month doesn't have, such as `31st April`, and an ordinal that is wrong, such as `1th`.
- Backlinks
	- The page with the property is a backlink on the journal of every matching day there is a journal for, in every year. No journal is made for the purpose, since that would be a page for each year to come, so a year's day lists it from when that day's journal exists. [[Links]]
	- Nothing is rewritten, and the properties block is the source in each: the backlink is from there.
- The 29th of February
	- `29th February` is a day, and appears on the 29th in a leap year. In a year with no 29th it appears on the 28th, so it is never skipped: someone born on a leap day is marked before their birthday and not after.
	- An anniversary of a leap day follows the same rule.
