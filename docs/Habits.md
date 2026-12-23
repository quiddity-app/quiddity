alias:: past picks

- What has been picked from the lists Quiddity offers, on each of a [[Graph]]'s devices, so that a list can put first what is usually wanted. So far it is only the counting, `Habits` in [[quiddity-sync]], and the [[Ranking]] of titles by it in [[quiddity-view]]: nothing records a pick yet, so nothing is ranked by one.
- What is counted
	- Two sorts of thing: an [[Entity]], by whichever of its names it was picked, and a property key, picked as the way to qualify a link. [[Disambiguation]]
	- Not what was typed, or what was passed over.
	- A count halves every 30 days. One device can count for at most 8 for any one thing, so that an old favourite can be overtaken. A single pick is forgotten after 100 days, and a device keeps its strongest 1,000.
- How it works
	- A count is kept as one time: when it will have faded to one. That stays the same as the count fades, so nothing is rewritten as time goes by, and it only moves later as more is picked.
	- Only a device adds to its own counts, so of two copies of one the later time is the newer. Copies merge in any order, and any number of times, without counting a pick twice. What a thing counts for is the sum over the devices.
	- A time too far ahead to be honest came from a clock that was wrong. It is dropped, or it would be a favourite that never faded.
	- They are not in the graph's document, where every pick would be history for ever. [[Compaction]]
- Planned, not built: recording picks in [[The UI]], ranking the ways to qualify a link by them, and passing them between devices as [[Presence]] is.
- Tested as properties: however copies pass between devices, they come to agree, and every pick is counted once, by its age. [[Testing]]
