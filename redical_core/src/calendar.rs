use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::inverted_index::{IndexedConclusion, InvertedCalendarIndex, InvertedEventIndex};

use crate::utils::{KeyValuePair, UpdatedHashMapMembers};

use crate::geo_index::{GeoPoint, GeoSpatialCalendarIndex};

use crate::event::{Event, EventIndexes, IndexedProperties};
use crate::event_occurrence_override::EventOccurrenceOverride;

use redical_ical::{
    content_line::ContentLine,
    properties::{CalendarProperty, ICalendarProperty, UIDProperty},
    ICalendarComponent, RenderingContext,
};

#[derive(Debug, PartialEq, Clone, Serialize, Deserialize)]
pub struct Calendar {
    pub uid: UIDProperty,
    // Each Event sits behind an `Arc` so a copy of the Calendar shares its Events. A write copies
    // only the Event it changes.
    pub events: BTreeMap<String, Arc<Event>>,
    pub indexes_active: bool,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_categories: InvertedCalendarIndex<String>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_location_type: InvertedCalendarIndex<String>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_related_to: InvertedCalendarIndex<KeyValuePair>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_geo: GeoSpatialCalendarIndex,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_class: InvertedCalendarIndex<String>,
}

// Nothing reads the fields. They exist so the indexes drop wherever this struct drops.
#[allow(dead_code)]
#[derive(Debug)]
struct CalendarIndexes {
    categories: InvertedCalendarIndex<String>,
    location_type: InvertedCalendarIndex<String>,
    related_to: InvertedCalendarIndex<KeyValuePair>,
    geo: GeoSpatialCalendarIndex,
    class: InvertedCalendarIndex<String>,
}

/// The indexes that `Calendar::validate_and_replace_indexes` replaced or
/// `Calendar::disable_and_remove_indexes` removed. Dropping a large Calendar's indexes takes about
/// 100ms, so the caller can drop them on another thread.
#[derive(Debug, Default)]
pub struct ReplacedIndexes {
    calendar: Option<CalendarIndexes>,
    events: Vec<EventIndexes>,
}

impl Calendar {
    pub fn new(uid: String) -> Self {
        Calendar {
            uid: uid.into(),
            events: BTreeMap::new(),
            indexes_active: true,
            indexed_categories: InvertedCalendarIndex::new(),
            indexed_location_type: InvertedCalendarIndex::new(),
            indexed_related_to: InvertedCalendarIndex::new(),
            indexed_geo: GeoSpatialCalendarIndex::new(),
            indexed_class: InvertedCalendarIndex::new(),
        }
    }

    pub fn insert(&mut self, property: CalendarProperty) -> Result<&Self, String> {
        match property {
            CalendarProperty::UID(uid_property) => {
                if self.uid.uid != uid_property.uid {
                    return Err(format!(
                        "Inserted calendar UID: {} does not match existing UID: {}",
                        uid_property.uid, self.uid.uid
                    ));
                }
            }
        }

        Ok(self)
    }

    pub fn get_event(&self, event_uid: &String) -> Option<&Event> {
        self.events.get(event_uid).map(|event| event.as_ref())
    }

    /// Returns the Event, or the error the commands reply with when no Event has the UID.
    pub fn try_get_event(&self, event_uid: &str) -> Result<&Event, String> {
        self.events
            .get(event_uid)
            .map(|event| event.as_ref())
            .ok_or_else(|| missing_event_error(event_uid))
    }

    fn try_get_event_mut(&mut self, event_uid: &str) -> Result<&mut Event, String> {
        self.events
            .get_mut(event_uid)
            .map(Arc::make_mut)
            .ok_or_else(|| missing_event_error(event_uid))
    }

    /// Stores the Event and returns the Event it replaces, if any.
    pub fn insert_event(&mut self, event: Event) -> Option<Arc<Event>> {
        self.events
            .insert(event.uid.uid.to_string(), Arc::new(event))
    }

    pub fn remove_event(&mut self, event_uid: &String) -> Option<Arc<Event>> {
        self.events.remove(event_uid)
    }

    /// Stores the Event in place of the stored Event with its UID, and moves that Event's
    /// Overrides onto it. Then updates the indexes. The caller validates the Event.
    ///
    /// The stored Event is copied only if a query shares it. Each Event index whose base
    /// property is unchanged moves across as it is, and leaves the Calendar index untouched.
    pub fn replace_event(&mut self, mut event: Event) -> Result<(), String> {
        let event_uid = event.uid.uid.to_string();

        let mut existing_event = self.remove_event(&event_uid).map(Arc::unwrap_or_clone);

        if let Some(existing_event) = existing_event.as_mut() {
            event.overrides = std::mem::take(&mut existing_event.overrides);
        }

        if !self.indexes_active {
            self.insert_event(event);

            return Ok(());
        }

        let (categories_index, categories) = carry_over_index(
            existing_event.as_mut(),
            &event,
            |existing_event| &mut existing_event.indexed_categories,
            |properties| &properties.categories,
            InvertedEventIndex::<String>::new_from_event_categories,
        );

        let (location_type_index, location_type) = carry_over_index(
            existing_event.as_mut(),
            &event,
            |existing_event| &mut existing_event.indexed_location_type,
            |properties| &properties.location_type,
            InvertedEventIndex::<String>::new_from_event_location_type,
        );

        let (related_to_index, related_to) = carry_over_index(
            existing_event.as_mut(),
            &event,
            |existing_event| &mut existing_event.indexed_related_to,
            |properties| &properties.related_to,
            InvertedEventIndex::<KeyValuePair>::new_from_event_related_to,
        );

        let (geo_index, geo) = carry_over_index(
            existing_event.as_mut(),
            &event,
            |existing_event| &mut existing_event.indexed_geo,
            |properties| &properties.geo,
            InvertedEventIndex::<GeoPoint>::new_from_event_geo,
        );

        let (class_index, class) = carry_over_index(
            existing_event.as_mut(),
            &event,
            |existing_event| &mut existing_event.indexed_class,
            |properties| &properties.class,
            InvertedEventIndex::<String>::new_from_event_class,
        );

        event.indexed_categories = Some(categories_index);
        event.indexed_location_type = Some(location_type_index);
        event.indexed_related_to = Some(related_to_index);
        event.indexed_geo = Some(geo_index);
        event.indexed_class = Some(class_index);

        self.insert_event(event);

        let mut calendar_index_updater = CalendarIndexUpdater::new(&event_uid, self);

        calendar_index_updater.update_indexed_categories(&categories)?;
        calendar_index_updater.update_indexed_location_type(&location_type)?;
        calendar_index_updater.update_indexed_related_to(&related_to)?;
        calendar_index_updater.update_indexed_geo(&geo)?;
        calendar_index_updater.update_indexed_class(&class)?;

        Ok(())
    }

    /// Runs `change` on one Event in place, then updates the Calendar indexes. `change` must add
    /// or remove Overrides only at `timestamps`. It must update the Event's indexes only when
    /// `indexes_active` is set.
    ///
    /// The Event is copied only if a query shares it. Only the index terms that name one of the
    /// timestamps are diffed, so the cost does not grow with the Event's other Overrides.
    pub fn change_event_overrides<T>(
        &mut self,
        event_uid: &str,
        timestamps: &[i64],
        change: impl FnOnce(&mut Event) -> Result<T, String>,
    ) -> Result<T, String> {
        let indexes_active = self.indexes_active;

        let event = self.try_get_event_mut(event_uid)?;

        if !indexes_active {
            return change(event);
        }

        let categories = touched_terms(&event.indexed_categories, timestamps);
        let location_type = touched_terms(&event.indexed_location_type, timestamps);
        let related_to = touched_terms(&event.indexed_related_to, timestamps);
        let geo = touched_terms(&event.indexed_geo, timestamps);
        let class = touched_terms(&event.indexed_class, timestamps);

        let result = change(event)?;

        let categories = touched_terms_diff(categories, &event.indexed_categories, timestamps);
        let location_type =
            touched_terms_diff(location_type, &event.indexed_location_type, timestamps);
        let related_to = touched_terms_diff(related_to, &event.indexed_related_to, timestamps);
        let geo = touched_terms_diff(geo, &event.indexed_geo, timestamps);
        let class = touched_terms_diff(class, &event.indexed_class, timestamps);

        let mut calendar_index_updater = CalendarIndexUpdater::new(event_uid, self);

        calendar_index_updater.update_indexed_categories(&categories)?;
        calendar_index_updater.update_indexed_location_type(&location_type)?;
        calendar_index_updater.update_indexed_related_to(&related_to)?;
        calendar_index_updater.update_indexed_geo(&geo)?;
        calendar_index_updater.update_indexed_class(&class)?;

        Ok(result)
    }

    /// Removes the Overrides at `timestamps` from one Event in place and returns them, in the
    /// order of `timestamps`. Then updates the Calendar indexes.
    ///
    /// The Event is copied only if a query shares it. Each Event index is walked once: removing
    /// the exceptions also yields the terms to diff.
    pub fn remove_event_overrides(
        &mut self,
        event_uid: &str,
        timestamps: &[i64],
    ) -> Result<Vec<(i64, EventOccurrenceOverride)>, String> {
        let indexes_active = self.indexes_active;

        let event = self.try_get_event_mut(event_uid)?;

        let removed_overrides = timestamps
            .iter()
            .filter_map(|timestamp| {
                event
                    .overrides
                    .remove(timestamp)
                    .map(|removed_override| (*timestamp, removed_override))
            })
            .collect();

        // While the indexes are disabled, no Event has an index, and none is built.
        if !indexes_active {
            return Ok(removed_overrides);
        }

        let categories = remove_from_event_index(
            event,
            |event| &mut event.indexed_categories,
            InvertedEventIndex::<String>::new_from_event_categories,
            timestamps,
        );

        let location_type = remove_from_event_index(
            event,
            |event| &mut event.indexed_location_type,
            InvertedEventIndex::<String>::new_from_event_location_type,
            timestamps,
        );

        let related_to = remove_from_event_index(
            event,
            |event| &mut event.indexed_related_to,
            InvertedEventIndex::<KeyValuePair>::new_from_event_related_to,
            timestamps,
        );

        let geo = remove_from_event_index(
            event,
            |event| &mut event.indexed_geo,
            InvertedEventIndex::<GeoPoint>::new_from_event_geo,
            timestamps,
        );

        let class = remove_from_event_index(
            event,
            |event| &mut event.indexed_class,
            InvertedEventIndex::<String>::new_from_event_class,
            timestamps,
        );

        let mut calendar_index_updater = CalendarIndexUpdater::new(event_uid, self);

        calendar_index_updater.update_indexed_categories(&categories)?;
        calendar_index_updater.update_indexed_location_type(&location_type)?;
        calendar_index_updater.update_indexed_related_to(&related_to)?;
        calendar_index_updater.update_indexed_geo(&geo)?;
        calendar_index_updater.update_indexed_class(&class)?;

        Ok(removed_overrides)
    }

    fn take_indexes(&mut self) -> CalendarIndexes {
        CalendarIndexes {
            categories: std::mem::take(&mut self.indexed_categories),
            location_type: std::mem::take(&mut self.indexed_location_type),
            related_to: std::mem::take(&mut self.indexed_related_to),
            geo: std::mem::replace(&mut self.indexed_geo, GeoSpatialCalendarIndex::new()),
            class: std::mem::take(&mut self.indexed_class),
        }
    }

    // Disable and clear the indexes on the Calendar.
    // This is useful when performing bulk data imports where we want to ingest the
    // Event's and EventOccurrenceOverride's as quickly as possible and build the indexes
    // at the end instead of slowing down down the process by ineffiently rebuilding throughout.
    pub fn disable_indexes(&mut self) {
        self.disable_and_remove_indexes(&mut ReplacedIndexes::default());
    }

    /// Disables the indexes like `disable_indexes`, and moves the Calendar and Event indexes it
    /// removes into `removed`.
    ///
    /// While the indexes are disabled, no Event has an index. So writes need not keep the Event
    /// indexes up to date, and a rebuild builds every Event index from the Event as it is then.
    pub fn disable_and_remove_indexes(&mut self, removed: &mut ReplacedIndexes) {
        self.indexes_active = false;

        removed.calendar = Some(self.take_indexes());

        for event in self.events.values_mut() {
            if event.has_any_index() {
                removed.events.push(Arc::make_mut(event).take_indexes());
            }
        }
    }

    /// Validates each Event, builds the Event indexes that are missing, and rebuilds the Calendar
    /// indexes from the Event indexes. Then turns the indexes on. Run it at the end of a bulk
    /// import, after `disable_indexes`.
    ///
    /// An Event index that exists is kept as it is. Writes keep each one up to date while the
    /// indexes are on, and none exists while they are off.
    pub fn validate_and_rebuild_indexes(&mut self) -> Result<bool, String> {
        self.validate_and_replace_indexes(&mut ReplacedIndexes::default())
    }

    /// Rebuilds the indexes like `validate_and_rebuild_indexes`, and moves the Calendar indexes it
    /// replaces into `replaced`. They move there even when the rebuild fails part way through.
    pub fn validate_and_replace_indexes(
        &mut self,
        replaced: &mut ReplacedIndexes,
    ) -> Result<bool, String> {
        replaced.calendar = Some(self.take_indexes());

        // Ensure indexes are re-enabled.
        self.indexes_active = true;

        let indexed_categories = &mut self.indexed_categories;
        let indexed_related_to = &mut self.indexed_related_to;
        let indexed_location_type = &mut self.indexed_location_type;
        let indexed_geo = &mut self.indexed_geo;
        let indexed_class = &mut self.indexed_class;

        for event in self.events.values_mut() {
            let event = Arc::make_mut(event);
            let event_uid = event.uid.uid.to_string();

            event.validate()?;
            event.build_missing_indexes();

            if let Some(indexed_event_categories) = &event.indexed_categories {
                for (indexed_term, indexed_conclusion) in &indexed_event_categories.terms {
                    indexed_categories.insert(
                        event_uid.to_owned(),
                        indexed_term.to_owned(),
                        indexed_conclusion,
                    )?;
                }
            }

            if let Some(indexed_event_related_to) = &event.indexed_related_to {
                for (indexed_term, indexed_conclusion) in &indexed_event_related_to.terms {
                    indexed_related_to.insert(
                        event_uid.to_owned(),
                        indexed_term.to_owned(),
                        indexed_conclusion,
                    )?;
                }
            }

            if let Some(indexed_event_location_type) = &event.indexed_location_type {
                for (indexed_term, indexed_conclusion) in &indexed_event_location_type.terms {
                    indexed_location_type.insert(
                        event_uid.to_owned(),
                        indexed_term.to_owned(),
                        indexed_conclusion,
                    )?;
                }
            }

            if let Some(indexed_event_geo) = &event.indexed_geo {
                for (indexed_long_lat_coord, indexed_conclusion) in &indexed_event_geo.terms {
                    indexed_geo.insert(
                        event_uid.to_owned(),
                        indexed_long_lat_coord,
                        indexed_conclusion,
                    )?;
                }
            }

            if let Some(indexed_event_class) = &event.indexed_class {
                for (indexed_term, indexed_conclusion) in &indexed_event_class.terms {
                    indexed_class.insert(
                        event_uid.to_owned(),
                        indexed_term.to_owned(),
                        indexed_conclusion,
                    )?;
                }
            }
        }

        Ok(true)
    }

    /// Reports whether `prune_events` would remove any Event, without changing the Calendar.
    pub fn has_events_to_prune(&self, from: i64, until: i64) -> bool {
        self.events
            .values()
            .any(|event| is_prunable(event, from, until))
    }

    // Iterates through associated events and finds those that have their last occurrence between
    // the from and until timestamps.
    pub fn prune_events(
        &mut self,
        from: i64,
        until: i64,
    ) -> Result<HashMap<String, Arc<Event>>, String> {
        let mut pruned_events = HashMap::new();

        let event_uids_to_prune = self
            .events
            .iter()
            .filter(|(_, event)| is_prunable(event, from, until))
            .map(|(uid, _)| uid.to_string())
            .collect::<Vec<String>>();

        for uid in event_uids_to_prune.iter() {
            if let Some(pruned_event) = self.remove_event(uid) {
                pruned_events.insert(uid.to_string(), pruned_event);
            }
        }

        Ok(pruned_events)
    }
}

/// Takes the stored Event's index when the base property it is built from is unchanged, since
/// the Overrides moved across with it. Otherwise builds the index for `event`. Returns the index
/// and the terms that change in the Calendar index.
fn carry_over_index<K, P>(
    existing_event: Option<&mut Event>,
    event: &Event,
    index: fn(&mut Event) -> &mut Option<InvertedEventIndex<K>>,
    base_property: fn(&IndexedProperties) -> &P,
    build: fn(&Event) -> InvertedEventIndex<K>,
) -> (
    InvertedEventIndex<K>,
    UpdatedHashMapMembers<K, IndexedConclusion>,
)
where
    K: std::hash::Hash + Clone + Eq,
    P: PartialEq,
{
    let (unchanged, existing_index) = match existing_event {
        Some(existing_event) => (
            base_property(&existing_event.indexed_properties)
                == base_property(&event.indexed_properties),
            index(existing_event).take(),
        ),

        None => (false, None),
    };

    match existing_index {
        Some(existing_index) if unchanged => {
            (existing_index, UpdatedHashMapMembers::new(None, None))
        }

        existing_index => {
            let built_index = build(event);

            let changed_terms = UpdatedHashMapMembers::new(
                existing_index
                    .as_ref()
                    .map(|existing_index| &existing_index.terms),
                Some(&built_index.terms),
            );

            (built_index, changed_terms)
        }
    }
}

fn touched_terms<K>(
    index: &Option<InvertedEventIndex<K>>,
    timestamps: &[i64],
) -> Option<HashMap<K, IndexedConclusion>>
where
    K: std::hash::Hash + Clone + Eq,
{
    index.as_ref().map(|index| index.terms_naming(timestamps))
}

fn touched_terms_diff<K>(
    before: Option<HashMap<K, IndexedConclusion>>,
    index: &Option<InvertedEventIndex<K>>,
    timestamps: &[i64],
) -> UpdatedHashMapMembers<K, IndexedConclusion>
where
    K: std::hash::Hash + Clone + Eq,
{
    let Some(before) = before else {
        // The change built this index from scratch, so every term is new.
        return UpdatedHashMapMembers::new(None, index.as_ref().map(|index| &index.terms));
    };

    let after = index
        .as_ref()
        .map(|index| index.terms_naming_or_in(timestamps, &before));

    UpdatedHashMapMembers::new(Some(&before), after.as_ref())
}

// An Event without the index gets it built, so every term is new.
fn remove_from_event_index<K>(
    event: &mut Event,
    index: fn(&mut Event) -> &mut Option<InvertedEventIndex<K>>,
    build: fn(&Event) -> InvertedEventIndex<K>,
    timestamps: &[i64],
) -> UpdatedHashMapMembers<K, IndexedConclusion>
where
    K: std::hash::Hash + Clone + Eq,
{
    if let Some(existing_index) = index(event) {
        let changed_terms = existing_index.remove_overrides(timestamps);

        return UpdatedHashMapMembers::new(Some(&changed_terms.before), Some(&changed_terms.after));
    }

    let built_index = build(event);
    let changed_terms = UpdatedHashMapMembers::new(None, Some(&built_index.terms));

    *index(event) = Some(built_index);

    changed_terms
}

fn missing_event_error(event_uid: &str) -> String {
    format!("No event with UID: '{event_uid}' found")
}

fn is_prunable(event: &Event, from: i64, until: i64) -> bool {
    event
        .is_last_occurrence_between(from, until)
        .unwrap_or(false)
}

impl ICalendarComponent for Calendar {
    fn to_content_line_set_with_context(
        &self,
        context: Option<&RenderingContext>,
    ) -> BTreeSet<ContentLine> {
        let mut serializable_properties: BTreeSet<ContentLine> = BTreeSet::new();

        serializable_properties.insert(self.uid.to_content_line_with_context(context));

        serializable_properties
    }
}

#[derive(Debug)]
pub struct CalendarIndexUpdater<'a> {
    pub event_uid: &'a str,
    pub calendar: &'a mut Calendar,
}

impl<'a> CalendarIndexUpdater<'a> {
    pub fn new(event_uid: &'a str, calendar: &'a mut Calendar) -> Self {
        CalendarIndexUpdater {
            event_uid,
            calendar,
        }
    }

    pub fn update_indexed_categories(
        &mut self,
        updated_event_categories_diff: &UpdatedHashMapMembers<String, IndexedConclusion>,
    ) -> Result<bool, String> {
        let indexed_categories = &mut self.calendar.indexed_categories;

        for removed_category in updated_event_categories_diff.removed.keys() {
            indexed_categories.remove(self.event_uid.to_owned(), removed_category.clone())?;
        }

        for (updated_category, updated_indexed_conclusion) in
            updated_event_categories_diff.updated.iter()
        {
            indexed_categories.insert(
                self.event_uid.to_owned(),
                updated_category.clone(),
                updated_indexed_conclusion,
            )?;
        }

        for (added_category, added_indexed_conclusion) in updated_event_categories_diff.added.iter()
        {
            indexed_categories.insert(
                self.event_uid.to_owned(),
                added_category.clone(),
                added_indexed_conclusion,
            )?;
        }

        Ok(true)
    }

    pub fn update_indexed_location_type(
        &mut self,
        updated_event_location_type_diff: &UpdatedHashMapMembers<String, IndexedConclusion>,
    ) -> Result<bool, String> {
        let indexed_location_type = &mut self.calendar.indexed_location_type;

        for removed_location_type in updated_event_location_type_diff.removed.keys() {
            indexed_location_type
                .remove(self.event_uid.to_owned(), removed_location_type.clone())?;
        }

        for (updated_location_type, updated_indexed_conclusion) in
            updated_event_location_type_diff.updated.iter()
        {
            indexed_location_type.insert(
                self.event_uid.to_owned(),
                updated_location_type.clone(),
                updated_indexed_conclusion,
            )?;
        }

        for (added_location_type, added_indexed_conclusion) in
            updated_event_location_type_diff.added.iter()
        {
            indexed_location_type.insert(
                self.event_uid.to_owned(),
                added_location_type.clone(),
                added_indexed_conclusion,
            )?;
        }

        Ok(true)
    }

    pub fn update_indexed_related_to(
        &mut self,
        updated_event_related_to_diff: &UpdatedHashMapMembers<KeyValuePair, IndexedConclusion>,
    ) -> Result<bool, String> {
        let indexed_related_to = &mut self.calendar.indexed_related_to;

        for removed_related_to in updated_event_related_to_diff.removed.keys() {
            indexed_related_to.remove(self.event_uid.to_owned(), removed_related_to.clone())?;
        }

        for (updated_related_to, updated_indexed_conclusion) in
            updated_event_related_to_diff.updated.iter()
        {
            indexed_related_to.insert(
                self.event_uid.to_owned(),
                updated_related_to.clone(),
                updated_indexed_conclusion,
            )?;
        }

        for (added_related_to, added_indexed_conclusion) in
            updated_event_related_to_diff.added.iter()
        {
            indexed_related_to.insert(
                self.event_uid.to_owned(),
                added_related_to.clone(),
                added_indexed_conclusion,
            )?;
        }

        Ok(true)
    }

    pub fn update_indexed_geo(
        &mut self,
        updated_event_geo_diff: &UpdatedHashMapMembers<GeoPoint, IndexedConclusion>,
    ) -> Result<bool, String> {
        let indexed_geo = &mut self.calendar.indexed_geo;

        for removed_long_lat_coord in updated_event_geo_diff.removed.keys() {
            indexed_geo.remove(self.event_uid.to_owned(), removed_long_lat_coord)?;
        }

        for (updated_long_lat_coord, updated_indexed_conclusion) in
            updated_event_geo_diff.updated.iter()
        {
            indexed_geo.insert(
                self.event_uid.to_owned(),
                updated_long_lat_coord,
                updated_indexed_conclusion,
            )?;
        }

        for (added_long_lat_coord, added_indexed_conclusion) in updated_event_geo_diff.added.iter()
        {
            indexed_geo.insert(
                self.event_uid.to_owned(),
                added_long_lat_coord,
                added_indexed_conclusion,
            )?;
        }

        Ok(true)
    }

    pub fn update_indexed_class(
        &mut self,
        updated_event_class_diff: &UpdatedHashMapMembers<String, IndexedConclusion>,
    ) -> Result<bool, String> {
        let indexed_class = &mut self.calendar.indexed_class;

        for removed_class in updated_event_class_diff.removed.keys() {
            indexed_class.remove(self.event_uid.to_owned(), removed_class.clone())?;
        }

        for (updated_class, updated_indexed_conclusion) in updated_event_class_diff.updated.iter() {
            indexed_class.insert(
                self.event_uid.to_owned(),
                updated_class.clone(),
                updated_indexed_conclusion,
            )?;
        }

        for (added_class, added_indexed_conclusion) in updated_event_class_diff.added.iter() {
            indexed_class.insert(
                self.event_uid.to_owned(),
                added_class.clone(),
                added_indexed_conclusion,
            )?;
        }

        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::testing::utils::build_event_and_overrides_from_ical;

    use redical_ical::values::date_time::DateTime;
    use std::str::FromStr;

    fn build_and_associate_event(calendar: &mut Calendar, uid: &str, rrule_ical: &str) -> Event {
        let mut event = Event::new(uid.to_string());
        let rrule_set = rrule_ical.parse().unwrap();

        event.schedule_properties.parsed_rrule_set = Some(rrule_set);

        calendar.insert_event(event.clone());

        event
    }

    fn build_indexed_calendar_with_location_types() -> Calendar {
        let mut calendar = Calendar::new("CALENDAR_UID".to_string());

        for (uid, location_type) in [("EVENT_ONE", "ONLINE"), ("EVENT_TWO", "HOTEL")] {
            let ical = format!(
                "DTSTART:20250101T090000Z RDATE:20250101T090000Z LOCATION-TYPE:{location_type}"
            );

            calendar.insert_event(Event::parse_ical(uid, &ical).unwrap());
        }

        calendar.validate_and_rebuild_indexes().unwrap();

        calendar
    }

    fn indexed_location_type_terms(calendar: &Calendar) -> BTreeSet<String> {
        calendar
            .indexed_location_type
            .terms
            .keys()
            .cloned()
            .collect()
    }

    #[test]
    fn it_clears_the_location_type_index_when_indexes_are_disabled() {
        let mut calendar = build_indexed_calendar_with_location_types();

        assert_eq!(
            indexed_location_type_terms(&calendar),
            BTreeSet::from(["HOTEL".to_string(), "ONLINE".to_string()]),
        );

        calendar.disable_indexes();

        assert_eq!(indexed_location_type_terms(&calendar), BTreeSet::new());
    }

    #[test]
    fn it_rebuilds_the_location_type_index_without_events_deleted_while_disabled() {
        let mut calendar = build_indexed_calendar_with_location_types();

        calendar.disable_indexes();
        calendar.remove_event(&"EVENT_TWO".to_string());
        calendar.validate_and_rebuild_indexes().unwrap();

        assert_eq!(
            indexed_location_type_terms(&calendar),
            BTreeSet::from(["ONLINE".to_string()]),
        );
    }

    #[test]
    fn it_clears_every_calendar_index_when_indexes_are_disabled() {
        let mut calendar = Calendar::new("CALENDAR_UID".to_string());

        let ical = "DTSTART:20250101T090000Z RDATE:20250101T090000Z CATEGORIES:CATEGORY_ONE LOCATION-TYPE:ONLINE RELATED-TO;RELTYPE=PARENT:PARENT_UID GEO:51.5074;-0.1278 CLASS:PUBLIC";

        calendar.insert_event(Event::parse_ical("EVENT_ONE", ical).unwrap());
        calendar.validate_and_rebuild_indexes().unwrap();

        assert!(!calendar.indexed_categories.terms.is_empty());
        assert!(!calendar.indexed_location_type.terms.is_empty());
        assert!(!calendar.indexed_related_to.terms.is_empty());
        assert_ne!(calendar.indexed_geo.coords.size(), 0);
        assert!(!calendar.indexed_class.terms.is_empty());

        calendar.disable_indexes();

        assert!(calendar.indexed_categories.terms.is_empty());
        assert!(calendar.indexed_location_type.terms.is_empty());
        assert!(calendar.indexed_related_to.terms.is_empty());
        assert_eq!(calendar.indexed_geo.coords.size(), 0);
        assert!(calendar.indexed_class.terms.is_empty());
    }

    #[test]
    fn it_clears_every_event_index_when_indexes_are_disabled() {
        let mut calendar = build_indexed_calendar_with_location_types();

        assert!(calendar
            .events
            .values()
            .all(|event| event.indexed_location_type.is_some()));

        calendar.disable_indexes();

        for (event_uid, event) in &calendar.events {
            assert!(event.indexed_categories.is_none(), "Event {event_uid}");
            assert!(event.indexed_location_type.is_none(), "Event {event_uid}");
            assert!(event.indexed_related_to.is_none(), "Event {event_uid}");
            assert!(event.indexed_geo.is_none(), "Event {event_uid}");
            assert!(event.indexed_class.is_none(), "Event {event_uid}");
        }
    }

    #[test]
    fn it_prunes_events_between_timestamps() {
        let from = DateTime::from_str("20250101T090000Z")
            .unwrap()
            .get_utc_timestamp(None);
        let until = DateTime::from_str("20250102T090000Z")
            .unwrap()
            .get_utc_timestamp(None);

        let mut calendar = Calendar::new("CALENDAR_UID".to_string());

        // Recurring event that does not terminate
        let event_one = build_and_associate_event(
            &mut calendar,
            "EVENT_ONE",
            "DTSTART:20241231T163000Z\nRRULE:FREQ=DAILY",
        );

        // Recurring event that terminates after the prune range
        let event_two = build_and_associate_event(
            &mut calendar,
            "EVENT_TWO",
            "DTSTART:20241231T163000Z\nRRULE:FREQ=DAILY;COUNT=10",
        );

        // Recurring event that terminates inside prune range
        let event_three = build_and_associate_event(
            &mut calendar,
            "EVENT_THREE",
            "DTSTART:20241231T163000Z\nRRULE:FREQ=DAILY;COUNT=2",
        );

        // Single event that terminates before prune range
        let event_four = build_and_associate_event(
            &mut calendar,
            "EVENT_FOUR",
            "DTSTART:20241231T163000Z\nRDATE:20241231T163000Z",
        );

        // Single event that terminates inside prune range
        let event_five = build_and_associate_event(
            &mut calendar,
            "EVENT_FIVE",
            "DTSTART:20250101T123000Z\nRDATE:20250101T123000Z",
        );

        assert_eq!(calendar.events.len(), 5);
        assert!(calendar.has_events_to_prune(from, until));

        let pruned_events = calendar.prune_events(from, until).unwrap();

        assert_eq!(calendar.events.len(), 3);
        assert!(!calendar.has_events_to_prune(from, until));
        assert_eq!(pruned_events.len(), 2);

        // Expected pruned events are removed
        assert_eq!(
            pruned_events,
            HashMap::from([
                ("EVENT_THREE".to_string(), Arc::new(event_three)),
                ("EVENT_FIVE".to_string(), Arc::new(event_five)),
            ]),
        );

        // Other events are still in the Calendar
        assert_eq!(calendar.events.get("EVENT_ONE"), Some(&Arc::new(event_one)));
        assert_eq!(calendar.events.get("EVENT_TWO"), Some(&Arc::new(event_two)));
        assert_eq!(
            calendar.events.get("EVENT_FOUR"),
            Some(&Arc::new(event_four))
        );
    }

    #[test]
    fn it_removes_and_returns_event_overrides_skipping_missing_timestamps() {
        let event = build_event_and_overrides_from_ical(
            "EVENT_UID",
            vec![
                "DTSTART:19700101T000000Z",
                "RRULE:FREQ=MINUTELY;INTERVAL=1;COUNT=10",
            ],
            vec![
                ("19700101T000100Z", vec!["CATEGORIES:ONE"]),
                ("19700101T000200Z", vec!["CATEGORIES:TWO"]),
                ("19700101T000300Z", vec!["CATEGORIES:THREE"]),
            ],
        );

        let override_at = |timestamp: i64| event.overrides.get(&timestamp).unwrap().clone();

        let expected_removed = vec![(60, override_at(60)), (180, override_at(180))];
        let expected_remaining = BTreeMap::from([(120, override_at(120))]);

        let mut calendar = Calendar::new("CALENDAR_UID".to_string());

        calendar.insert_event(event.clone());
        calendar.validate_and_rebuild_indexes().unwrap();

        assert_eq!(
            calendar.remove_event_overrides("EVENT_UID", &[60, 90, 180]),
            Ok(expected_removed),
        );

        assert_eq!(
            calendar.try_get_event("EVENT_UID").unwrap().overrides,
            expected_remaining,
        );
    }

    #[test]
    fn it_fails_to_remove_overrides_from_a_missing_event() {
        let mut calendar = Calendar::new("CALENDAR_UID".to_string());

        assert_eq!(
            calendar.remove_event_overrides("EVENT_UID", &[60]),
            Err(String::from("No event with UID: 'EVENT_UID' found")),
        );
    }
}
