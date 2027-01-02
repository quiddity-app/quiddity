alias:: replica

- A graph is everything you keep in Quiddity: every [[Entity]] and [[Block]], and the history of how they came to be.
- Every device holds the whole graph, its own replica, and works on it offline. Replicas [exchange their changes]([[Sync]]) when they meet.
- A graph has an [ID of its own]([[Identity]]), made with it and kept in its document, which tells it from every other.
- A graph is shared whole, or not at all. Which devices hold it is the [[Device list]].
- On disk a graph is [a directory]([[Storage]]), made with [`quiddity-node init`]([[quiddity-node]]). The app keeps one or more in its data directory: [[Several graphs]].
- It is one [[Loro]] document, so an edit that touches many blocks, such as moving a tree, is one change that syncs and [undoes]([[Undo]]) as a unit.
- Not to be confused with the [[Graph view]], which draws the entities and the links between them.
