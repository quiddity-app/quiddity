alias:: [Meta-properties, meta-property, ## properties]

- A meta-property says something about a property itself: which values it takes, what it may be applied to, how many values it may have, and how it relates entities to one another. They are how a graph builds its own taxonomies (parents and children, kinds and subkinds) out of [[Properties]] it defines, with nothing in code.
- Writing them
	- `##key`, `##key(parameter)` or `##key:: value`, on a line of its own in the properties block of a property's entity: the one entity with the property's name, which defines it. [[Entity]] [[Properties]]
		- ```
		  parent                       ← the property's entity
		  └─ ##values(#type(place))    ← its properties block
		     ##applies-to(#type(place))
		     ##cardinality(0..1)
		     ##transitive
		     ##inverse(children)
		  ```
	- The set is fixed: Quiddity gives each one its meaning, and they can't be defined in the graph. `##` is a namespace of its own, so `##inverse` has nothing to do with a property called `inverse`.
	- They are drawn as text, `##key` and the parameter as written. Anywhere else, a `##` line has no effect, and the line is flagged. `##id` goes in any block, and so does `##blob`, as a block's first line. [[Binaries]]
	- `##id(0198f0c4-…)` gives a block an ID to be referred to by, and unlike the rest goes in any block. [[id]]
	- `##journal(2026-10-25)` is another that isn't about a property: it makes an entity that day's [[Journal]]. It needs a day, and is flagged without one.
	- `##tag:: [a, b]` is the one that isn't about a property: it goes in the properties block of any entity, and is the long form of `#a #b`. It needs a value, and a bare `##tag` is flagged. [[tags]]
	- They are meant to be written once, when a property is set up, and seldom touched after. Changing one changes what every use of the property means, and nothing is rewritten.
- The meta-properties
	- | Written | Says |
	  |---|---|
	  | `##value-type(date)` | how values are read: `text`, `number`, `boolean`, `date`, `datetime`, `day`, `anniversary` or `ref`, or a union of them: see [[Properties]] |
	  | `##values(query)` | which entities a value may refer to |
	  | `##applies-to(query)` | which entities may have the property |
	  | `##cardinality(0..1)` | how many values an entity may have |
	  | `##transitive` | an entity has the property's values' values too |
	  | `##inherits` | an entity has the other properties of the entities it refers to |
	  | `##through(property)` | an entity has the values its values have of another property |
	  | `##inverse(label)` | the name of the relation the other way round |
	  | `##symmetric` | the relation holds both ways |
	  | `##date-for(query)` | the property to read the day of the entities the query finds from |
	  | `##contact(phone:work)` | the field of a contact that the property's values fill. [[Contacts]] |
	- `##values` and `##applies-to` take a query. [[Queries]]
	- `##contact` takes a field, `phone`, `email`, `address`, `organisation`, `job-title`, `nickname`, `website`, `birthday` or `note`, and after a colon a label for the values: `##contact(email:work)`. It says nothing about how values are read, so a birthday also wants `##value-type(anniversary)`. [[Recurring days]] [[Contacts]]
	- `##cardinality` is written as UML writes multiplicity: `1`, `0..1`, `1..*`, `2..5`, or `*` for any number. It counts values, not lines: `#steps([a, b, c])` is three, and so are three `#step` lines. A list keeps its order; that is all that makes it different.
	- `##date-for` takes a query too, and implies `date` for the property unless `##value-type` says otherwise.
	- `##values`, `##transitive`, `##inherits`, `##through`, `##inverse` and `##symmetric` only make sense for references, so a property with any of them is a `ref` property unless `##value-type` says otherwise. As now, a bare name in a reference is a name: with `parent` a reference, `parent:: Scotland` means `parent:: [[Scotland]]`. [[Links]]
- Defaults
	- A property with no meta-properties is text, with any number of values, on anything.
	- Quiddity's own properties ([[type]], [[alias]], [[favourite]] and [[title]]) have built-in meta-properties, so a new graph needs nothing written into it. A property entity overrides each one it writes, so they are editable like any other.
	- Quiddity defines no taxonomy of its own. There is no built-in `supertype` or `parent`: a graph makes the ones it wants.
- Transitive properties
	- With `##transitive` on [[type]], `Oak` with `type:: tree`, and `tree` with `type:: plant`, Oak's types are tree and plant, and the query `#type(plant)` finds both Oak and tree.
	- Values are followed to the entities they refer to, as far as they go. A cycle, an entity that is its own ancestor, is followed once round and flagged.
- Following another property
	- `##through(parent)` on [[type]] says that an entity has the types its types have as `parent`, as well as its own. It is a property chain: where `##transitive` follows one property through itself, `##through` follows a different one, so that being of a class and being a subclass of one can be separate properties.
	- With `parent:: Persons` on `Biblical figures`, and `type:: Biblical figures` on `Moses`, Moses is of type Persons too. `#type(Persons)` finds him, and `#instances(Persons)` is written the other way, as for any inverse. The class may itself have a `parent`, and so on as far as they go; a cycle is followed once round.
	- The property it goes through must be a reference, or its values refer to nothing and there is nothing to follow.
	- Only what is written counts as direct. Moses is an instance of Biblical figures as written and of Persons only through it, listed under Inherited with the class it comes by.
- Inheriting
	- With `##inherits` on a property, an entity has the properties of each entity the property refers to, as well as its own. The entities it inherits from may themselves inherit, and so on.
	- A taxonomy, for example: `supertype`, with `##transitive`, `##inherits` and `##inverse(subtypes)`. If `tree` has `supertype:: plant` and `plant` has `#alive`, then tree is `#alive` too, a query for `#alive` finds it, and plant's page lists tree under subtypes.
	- Its own values come first: a property an entity writes itself is not inherited, so a `cardinality` of one isn't broken by inheritance.
	- Not inherited: the inheriting property itself (that is what `##transitive` is for), what identifies an entity ([[title]] and [[alias]]), and [[favourite]], which is said of one entity and not of its kind. What an entity is identified by is read from its own properties only, so inheriting `type:: property` doesn't make a property entity. [[Duplicates]]
	- An entity's page lists what it has from others under Inherited, below its body, apart from what it writes itself: each value with a link to the entity it is written on. A value that can be reached more than one way is listed once. Values a transitive property reaches are listed there too.
- Inverses
	- `##inverse(children)` on `parent` gives each entity a list headed children: the entities whose `parent` is it. It is shown below the entity's body, above the references, as a tree of children's children, open by default. A tree stops at 100 entities, showing all of an entity's children before any of theirs, and says how many more an entity has where it stops; they are on that entity's own page. An entity isn't repeated beneath itself.
	- With `##through` on the property, a class's list also nests what is of its subclasses under each subclass, the instances of Biblical figures under Biblical figures in Persons' instances, in italics because it isn't itself an instance. A subclass with nothing of it is left out, and an entity is directly related only if it is written so: Persons' instances are those written `type:: Persons`, plus the subclasses that hold the rest.
	- Queries can use the label: `#children(Edinburgh)` finds entities with Edinburgh as a child, Edinburgh's parents. For a transitive property, that includes its grandparents, as `#parent(Scotland)` includes Scotland's grandchildren.
	- If several properties have the same label, the list has what any of them relate. An entity counts as direct, on the page, if any of them refers to it as written.
	- The label can't be written as a property (a `children:: Edinburgh` line is an ordinary `children` property, unrelated to `parent`), and a property entity named for a label is flagged.
	- `##symmetric` is for relations like `sibling` or `spouse`: if Ann's sibling is Bob, Bob's sibling is Ann, whichever of them it is written on. A symmetric property is its own inverse.
- Dating entities
	- `##date-for(#class(Sermon))` on `on-date` says that `on-date` is where the day of a sermon is read from: an entity with `class:: Sermon` and `on-date:: 2026-11-27` is of that day, and nothing else needs writing. A [[Journal]] is of its own day without it.
	- An entity has a day only if the properties that give it one agree on a single day: none, or two different ones, and it has no day, so nothing is guessed. The same day twice is one day. A date-time counts as the day it is written with, and a link to a journal as that journal's day. It is the effective properties that are read, so a day can be inherited like any other value, and a flag for the cardinality is left to `##cardinality`.
	- Linked references split in two: the entities with a day, latest first, each with its day beside its name, and then those without, by name. The day is also what a [[Journal]] is sorted by there, so the two are sorted together. Inverse lists are not yet split this way. [[Links]]
- Flags
	- Like the rest of a schema, meta-properties never reject anything: the text is what it is, and what doesn't fit is flagged where it is written. A flagged line is ringed, and says why when hovered over. A flag with no line to go on, such as a property the entity should have and doesn't, is listed under the entity's title.
	- A value that isn't of the `##value-type`, or of none of its types if it is a union.
	- A reference whose target doesn't match `##values`. A link to nowhere is not flagged: it has no target to judge.
	- An entity that has a property but doesn't match its `##applies-to`. Only the properties it writes itself are checked: one it inherits isn't, since there would be nothing on its page to change.
	- More values than `##cardinality` allows, or fewer. Fewer includes none at all, where `##applies-to` says the entity should have the property: with `##applies-to(#type(person))` and `##cardinality(1)`, a person without one is flagged. Fewer counts every value the entity has, inherited ones included, as a query does; more counts only what it writes.
	- A cycle in a transitive property.
	- A meta-property Quiddity doesn't know, a parameter it can't read, or one outside a property entity's properties block.
- How it works
	- [[quiddity-syntax]] reads a `##key(…)` line as a meta-property, keeping the parameter as text. It finds the closing parenthesis by reading the parameter as the query parser does, so a query needs no escaping, and a line that is a meta-property isn't scanned for `#tags`. Links in a parameter that reads as a query are links like any other, and show in references. A properties block may hold meta-property lines as well as property lines. `##key:: value` is read the way a property line is, so its links count and its value shows on the line.
		- A parameter ending in a backslash, `##k(C:\ )`, needs the space: `\)` would be a literal parenthesis.
	- [[quiddity-core]] reads each property's meta-properties into its schema, and, after building the index, works out each entity's effective properties (its own, inherited, transitive, through and symmetric) by repeating until nothing changes, which copes with cycles. [[Queries]] are answered against the effective properties; the checks look at what is written, except that the fewest a cardinality allows is counted from the effective ones.
	- A reference refers to an entity only if it resolves to exactly one. An ambiguous link, or one to nowhere, is followed nowhere and checked against nothing.
	- The work grows with the graph and how far its relations reach, and is redone at every rebuild of the index. On a graph of 3,150 pages it is about 20 ms of an 80 ms rebuild. [[Performance]]
	- `Index::effective_date` in [[quiddity-core]] finds an entity's day by asking each property with a `##date-for` whether it finds the entity, which is done when a list of references is made and not at every rebuild.
	- [[quiddity-view]] puts each flag on its line, in words, and gives an entity's page its inherited values and inverse trees.
	- They replace the `value-type::`, `form::` and `cardinality::` lines that a property entity is read for today. `form` goes: a list is always allowed.
