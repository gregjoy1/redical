# RediCal

RediCal stores recurring calendar events, expands them into individual dated instances, and answers queries over those instances. It follows the iCalendar standard for how events and their overrides are defined. It is mainly a cache of events that another application owns.

## Calendars and events

**Calendar**:
A named collection of **Events** that are queried together.
_Avoid_: Key, store

**Source System**:
The application that owns the **Events** and **Overrides** that a **Calendar** holds a copy of. Some applications may use RediCal as the source of truth instead.
_Avoid_: Master data store, upstream, origin

**Event**:
A single iCalendar event in a **Calendar**, identified by its UID, with a **Schedule** and properties that apply to every **Occurrence**.
_Avoid_: Booking, session, series

**Schedule**:
The set of rules on an **Event** that decide when its **Occurrences** happen: start, end or duration, recurrence rules, and added or excluded dates.
_Avoid_: Recurrence, timetable

**Occurrence**:
One start time that an **Event**'s **Schedule** produces.
_Avoid_: Recurrence, date, slot

**Final Occurrence**:
The last **Occurrence** an **Event**'s **Schedule** produces. An Event whose Schedule repeats forever has no Final Occurrence.
_Avoid_: End date, last date

## Overrides and instances

**Override**:
A set of property values that replace an **Event**'s values for the **Occurrence** at one fixed start time. It can't move that Occurrence to another time.
_Avoid_: Exception, modification, reschedule, event occurrence override (in prose)

**Orphaned Override**:
An **Override** whose start time matches no **Occurrence** in the current **Schedule**. It has no effect, but it applies again if a **Schedule** change brings back an Occurrence at that time.
_Avoid_: Stale override, dangling override

**Event Instance**:
One **Occurrence** combined with its **Event**'s properties and any **Override** for that Occurrence. It is what queries return.
_Avoid_: Occurrence (when properties are included), expanded event

**Extrapolation**:
Turning an **Event**'s **Schedule** and **Overrides** into its **Event Instances**.
_Avoid_: Expansion, materialisation

## Properties

**Indexed Property**:
A property that queries can filter on: categories, related-to, class, **Location Type**, or geo position.
_Avoid_: Searchable property, filter field

**Location Type**:
A free-text label for where or how an **Event** happens, such as `ONLINE`. It is indexed separately so that categories don't have to carry location labels too.
_Avoid_: Venue type, location category

**Related-To**:
An indexed reference from an **Event** to something else, made of a relation type and an identifier. For example, a parent and its ID, or an account and its ID.
_Avoid_: Link, parent (as a general term), foreign key

**Passive Property**:
A property that queries can't filter on. It is copied unchanged onto each **Event Instance**.
_Avoid_: Plain property, metadata

## Querying

**Event Query**:
A query that returns matching **Events**.

**Event Instance Query**:
A query that returns matching **Event Instances**, within an optional time range.

**Query Property**:
A RediCal-specific `X-` property that expresses one part of a query, such as a filter, a time bound, an order, or a limit.
_Avoid_: Query parameter, filter argument

**Query Group**:
A bracketed set of **Query Properties** joined by `AND` or `OR`. Query Groups can nest.
_Avoid_: Where group, grouped where property

## Housekeeping

**Pruning**:
Deleting **Events** whose **Final Occurrence** falls in a date range, or deleting **Overrides** whose start time falls in a date range. Events with no Final Occurrence are never pruned.
_Avoid_: Cleanup, expiry
