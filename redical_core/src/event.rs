use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use rrule::{RRuleError, RRuleSet};

use redical_ical::{
    content_line::ContentLine,
    properties::{
        CategoriesProperty, ClassProperty, DTEndProperty, DTStartProperty, DurationProperty,
        EventProperties, EventProperty, ExDateProperty, ExRuleProperty, GeoProperty,
        ICalendarDateTimeProperty, ICalendarGeoProperty, ICalendarProperty, LastModifiedProperty,
        LocationTypeProperty, PassiveProperty, RDateProperty, RRuleProperty, RelatedToProperty,
        UIDProperty,
    },
    ICalendarComponent, ICalendarEntity, RenderingContext,
};

use crate::event_occurrence_override::EventOccurrenceOverride;

use crate::event_occurrence_iterator::{
    EventOccurrenceIterator, FilterProperty, LowerBoundFilterCondition,
};

use crate::inverted_index::InvertedEventIndex;

use crate::queries::results::QueryableEntity;
use crate::queries::results_ordering::{OrderingCondition, QueryResultOrdering};

use crate::geo_index::GeoPoint;

use crate::utils::KeyValuePair;

#[derive(Default, Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct ScheduleProperties {
    pub rrule: Option<RRuleProperty>,
    pub exrule: Option<ExRuleProperty>,
    pub rdates: Option<HashSet<RDateProperty>>,
    pub exdates: Option<HashSet<ExDateProperty>>,
    pub duration: Option<DurationProperty>,
    pub dtstart: Option<DTStartProperty>,
    pub dtend: Option<DTEndProperty>,

    // Computed field -- cached parse of RRULE/EXRULE/RDATE/EXDATE properties.
    // Rebuilt by validate_and_rebuild_indexes() after deserialization.
    #[serde(skip)]
    pub parsed_rrule_set: Option<rrule::RRuleSet>,
}

impl ScheduleProperties {
    pub fn new() -> ScheduleProperties {
        ScheduleProperties {
            rrule: None,
            exrule: None,
            rdates: None,
            exdates: None,
            duration: None,
            dtstart: None,
            dtend: None,
            parsed_rrule_set: None,
        }
    }

    pub fn extract_serialized_rrule_ical_key_value_pair(&self) -> Option<KeyValuePair> {
        self.rrule
            .as_ref()
            .map(|property| property.to_content_line().into())
    }

    pub fn extract_serialized_exrule_ical_key_value_pair(&self) -> Option<KeyValuePair> {
        self.exrule
            .as_ref()
            .map(|property| property.to_content_line().into())
    }

    pub fn extract_serialized_rdates_ical_key_value_pairs(&self) -> Option<HashSet<KeyValuePair>> {
        self.rdates.as_ref().map(|properties| {
            let mut key_value_pairs = HashSet::new();

            for property in properties {
                key_value_pairs.insert(property.to_content_line().into());
            }

            key_value_pairs
        })
    }

    pub fn extract_serialized_exdates_ical_key_value_pairs(&self) -> Option<HashSet<KeyValuePair>> {
        self.exdates.as_ref().map(|properties| {
            let mut key_value_pairs = HashSet::new();

            for property in properties {
                key_value_pairs.insert(property.to_content_line().into());
            }

            key_value_pairs
        })
    }

    pub fn extract_serialized_duration_ical_key_value_pair(&self) -> Option<KeyValuePair> {
        self.duration
            .as_ref()
            .map(|property| property.to_content_line().into())
    }

    pub fn extract_serialized_dtstart_ical_key_value_pair(&self) -> Option<KeyValuePair> {
        self.dtstart
            .as_ref()
            .map(|property| property.to_content_line().into())
    }

    pub fn extract_serialized_dtend_ical_key_value_pair(&self) -> Option<KeyValuePair> {
        self.dtend
            .as_ref()
            .map(|property| property.to_content_line().into())
    }

    pub fn insert(&mut self, property: EventProperty) -> Result<&Self, String> {
        match property {
            EventProperty::RRule(property) => { self.rrule = Some(property); },
            EventProperty::ExRule(property) => { self.exrule = Some(property); },
            EventProperty::DTStart(property) => { self.dtstart = Some(property); },
            EventProperty::DTEnd(property) => { self.dtend = Some(property); },

            EventProperty::RDate(property) => {
                match &mut self.rdates {
                    Some(rdates) => { rdates.insert(property); },
                    None => { self.rdates = Some(HashSet::from([property])); }
                }
            },

            EventProperty::ExDate(property) => {
                match &mut self.exdates {
                    Some(exdates) => { exdates.insert(property); },
                    None => { self.exdates = Some(HashSet::from([property])); }
                }
            },

            EventProperty::Duration(property) => {
                self.duration = Some(property);
            },

            _ => {
                return Err(format!("Expected schedule property (RRULE, EXRULE, RDATE, EXDATE, DURATION, DTSTART, DTEND), received: {property:#?}"))
            }
        }

        Ok(self)
    }

    pub fn parse_rrule(&self) -> Result<RRuleSet, RRuleError> {
        let mut ical_parts = vec![];

        if let Some(rrule) = &self.rrule {
            ical_parts.push(rrule.render_ical());
        }

        if let Some(exrule) = &self.exrule {
            ical_parts.push(exrule.render_ical());
        }

        if let Some(rdates) = &self.rdates {
            rdates.iter().for_each(|rdates| {
                ical_parts.push(rdates.render_ical());
            });
        }

        if let Some(exdates) = &self.exdates {
            exdates.iter().for_each(|exdates| {
                ical_parts.push(exdates.render_ical());
            });
        }

        if let Some(dtstart) = &self.dtstart {
            ical_parts.push(dtstart.render_ical());

            // If parsed ical does not contain any RRULE or RDATE properties, we need to
            // artifically create them based on the specified DTSTART properties so that the
            // rrule_set date extrapolation works, even for a single date.
            //
            // NOTE: This has to be a single recurring RRULE instead of RDATE because the rrule
            // crate does not serialize the rdatess -
            // https://github.com/fmeringdal/rust-rrule/blob/main/rrule/src/core/rruleset.rs#L264
            //
            // This means that when the Calendar struct is persisted to disk as a string, it panics
            // when rehydrated with the following error:
            //
            // "RRule parsing error: Missing date generation property. There needs to be at least
            // one `RRULE` or `RDATE` to generate occurrences."
            if self.rrule.is_none()
                && (self.rdates.is_none()
                    || self.rdates.as_ref().is_some_and(|rdates| rdates.is_empty()))
            {
                ical_parts.push(RDateProperty::new_from(dtstart).render_ical());
            }
        }

        ical_parts.join("\n").parse::<RRuleSet>()
    }

    pub fn get_dtstart_timestamp(&self) -> Option<i64> {
        self.dtstart
            .as_ref()
            .map(|dtstart| dtstart.get_utc_timestamp())
    }

    pub fn get_dtend_timestamp(&self) -> Option<i64> {
        self.dtend.as_ref().map(|dtend| dtend.get_utc_timestamp())
    }

    pub fn get_duration_in_seconds(&self) -> Option<i64> {
        if let Some(parsed_duration) = self.duration.as_ref() {
            return Some(parsed_duration.duration.get_duration_in_seconds());
        }

        match (self.get_dtstart_timestamp(), self.get_dtend_timestamp()) {
            (Some(dtstart_timestamp), Some(dtend_timestamp)) => {
                Some(dtend_timestamp - dtstart_timestamp)
            }

            _ => None,
        }
    }

    pub fn build_parsed_rrule_set(&mut self) -> Result<(), rrule::RRuleError> {
        let parsed_rrule_set = self.parse_rrule()?;

        self.parsed_rrule_set = Some(parsed_rrule_set);

        Ok(())
    }
}

#[derive(Default, Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct IndexedProperties {
    pub geo: Option<GeoProperty>,
    pub related_to: Option<HashSet<RelatedToProperty>>,
    pub categories: Option<HashSet<CategoriesProperty>>,
    pub location_type: Option<LocationTypeProperty>,
    pub class: Option<ClassProperty>,
}

impl IndexedProperties {
    pub fn new() -> IndexedProperties {
        IndexedProperties {
            geo: None,
            related_to: None,
            categories: None,
            location_type: None,
            class: None,
        }
    }

    pub fn extract_all_location_type_strings(&self) -> Option<HashSet<String>> {
        self.location_type.as_ref().map(|location_type_property| {
            let mut location_types: HashSet<String> = HashSet::new();

            for location_type in &location_type_property.types {
                location_types.insert(location_type.to_string());
            }

            location_types
        })
    }

    pub fn extract_all_category_strings(&self) -> Option<HashSet<String>> {
        self.categories.as_ref().map(|categories_properties| {
            let mut categories: HashSet<String> = HashSet::new();

            for categories_property in categories_properties {
                for category in &categories_property.categories {
                    categories.insert(category.to_string());
                }
            }

            categories
        })
    }

    pub fn extract_all_related_to_key_value_pairs(&self) -> Option<HashSet<KeyValuePair>> {
        self.related_to.as_ref().map(|related_to_properties| {
            let mut related_to_key_value_pairs: HashSet<KeyValuePair> = HashSet::new();

            for related_to_property in related_to_properties {
                related_to_key_value_pairs.insert(related_to_property.to_reltype_uid_pair().into());
            }

            related_to_key_value_pairs
        })
    }

    pub fn extract_all_related_to_key_value_map(&self) -> Option<HashMap<String, HashSet<String>>> {
        self.related_to.as_ref().map(|related_to_properties| {
            let mut related_to_map = HashMap::new();

            for related_to_property in related_to_properties {
                related_to_map
                    .entry(related_to_property.get_reltype().to_string())
                    .and_modify(|uid_set: &mut HashSet<String>| {
                        uid_set.insert(related_to_property.uid.to_string());
                    })
                    .or_insert(HashSet::from([related_to_property.uid.to_string()]));
            }

            related_to_map
        })
    }

    pub fn extract_geo_point(&self) -> Option<GeoPoint> {
        self.geo
            .as_ref()
            .and_then(|geo_property| GeoPoint::try_from(geo_property.get_lat_long_pair()).ok())
    }

    pub fn extract_class(&self) -> Option<String> {
        self.class
            .as_ref()
            .map(|class_property| class_property.class.to_string())
    }

    pub fn insert(&mut self, property: EventProperty) -> Result<&Self, String> {
        match property {
            EventProperty::Class(property) => {
                self.class = Some(property);
            }

            EventProperty::Geo(property) => {
                self.geo = Some(property);
            }

            EventProperty::Categories(property) => {
                self.categories
                    .get_or_insert(HashSet::new())
                    .insert(property);
            }

            EventProperty::LocationType(property) => {
                self.location_type = Some(property);
            }

            EventProperty::RelatedTo(property) => {
                self.related_to
                    .get_or_insert(HashSet::new())
                    .insert(property);
            }

            _ => {
                return Err(format!(
                    "Expected indexable property (CATEGORIES, RELATED_TO), received: {}",
                    property.render_ical()
                ));
            }
        };

        Ok(self)
    }
}

#[derive(Default, Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct PassiveProperties {
    pub properties: BTreeSet<PassiveProperty>,
}

impl PassiveProperties {
    pub fn new() -> PassiveProperties {
        PassiveProperties {
            properties: BTreeSet::new(),
        }
    }

    /// Extract all passive properties serialized into a key/value pair and return them in a
    /// HashSet.
    pub fn extract_properties_serialized_ical_key_value_pairs(&self) -> HashSet<KeyValuePair> {
        let mut key_value_pairs = HashSet::new();

        for property in &self.properties {
            key_value_pairs.insert(property.to_content_line().into());
        }

        key_value_pairs
    }

    /// Extract all passive properties into a HashMap grouped by the property name.
    pub fn extract_properties_grouped_by_name(&self) -> HashMap<String, Vec<PassiveProperty>> {
        let mut passive_properties: HashMap<String, Vec<PassiveProperty>> = HashMap::new();

        for passive_property in &self.properties {
            passive_properties
                .entry(passive_property.get_property_name())
                .and_modify(|grouped_properties| {
                    grouped_properties.push(passive_property.to_owned())
                })
                .or_insert(vec![passive_property.to_owned()]);
        }

        passive_properties
    }

    pub fn insert(&mut self, property: EventProperty) -> Result<&Self, String> {
        match property {
            EventProperty::UID(_)
            | EventProperty::LastModified(_)
            | EventProperty::Class(_)
            | EventProperty::Geo(_)
            | EventProperty::Categories(_)
            | EventProperty::LocationType(_)
            | EventProperty::RelatedTo(_)
            | EventProperty::RRule(_)
            | EventProperty::ExRule(_)
            | EventProperty::DTStart(_)
            | EventProperty::DTEnd(_)
            | EventProperty::RDate(_)
            | EventProperty::ExDate(_)
            | EventProperty::Duration(_) => {
                return Err(format!(
                    "Expected passive property, received: {}",
                    property.render_ical()
                ));
            }

            EventProperty::Passive(passive_property) => {
                self.properties.insert(passive_property);
            }
        };

        Ok(self)
    }
}

#[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct Event {
    pub uid: UIDProperty,
    pub last_modified: LastModifiedProperty,

    pub schedule_properties: ScheduleProperties,
    pub indexed_properties: IndexedProperties,

    pub passive_properties: PassiveProperties,

    pub overrides: BTreeMap<i64, EventOccurrenceOverride>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_categories: Option<InvertedEventIndex<String>>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_location_type: Option<InvertedEventIndex<String>>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_related_to: Option<InvertedEventIndex<KeyValuePair>>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_geo: Option<InvertedEventIndex<GeoPoint>>,

    // Computed index field -- rebuilt by validate_and_rebuild_indexes() after deserialization.
    // Not serialized because it's derived from indexed_properties, not source data.
    #[serde(skip)]
    pub indexed_class: Option<InvertedEventIndex<String>>,
}

/// The indexes `Event::take_indexes` takes out of an Event.
// Nothing reads the fields. They exist so the indexes drop wherever this struct drops.
#[allow(dead_code)]
#[derive(Debug)]
pub(crate) struct EventIndexes {
    categories: Option<InvertedEventIndex<String>>,
    location_type: Option<InvertedEventIndex<String>>,
    related_to: Option<InvertedEventIndex<KeyValuePair>>,
    geo: Option<InvertedEventIndex<GeoPoint>>,
    class: Option<InvertedEventIndex<String>>,
}

impl Event {
    pub fn new(uid: String) -> Event {
        Event {
            uid: UIDProperty::from(uid),
            last_modified: LastModifiedProperty::new_from_now(false),

            schedule_properties: ScheduleProperties::new(),
            indexed_properties: IndexedProperties::new(),

            passive_properties: PassiveProperties::new(),

            overrides: BTreeMap::new(),
            indexed_categories: None,
            indexed_location_type: None,
            indexed_related_to: None,
            indexed_geo: None,
            indexed_class: None,
        }
    }

    pub fn validate(&mut self) -> Result<bool, String> {
        self.schedule_properties
            .build_parsed_rrule_set()
            .map_err(|error| error.to_string())?;

        Ok(true)
    }

    pub fn validate_and_rebuild_indexes(&mut self) -> Result<bool, String> {
        self.validate()?;

        self.rebuild_indexes()
    }

    pub fn rebuild_indexes(&mut self) -> Result<bool, String> {
        self.rebuild_indexed_categories()?;
        self.rebuild_indexed_location_type()?;
        self.rebuild_indexed_related_to()?;
        self.rebuild_indexed_geo()?;
        self.rebuild_indexed_class()?;

        Ok(true)
    }

    pub(crate) fn has_any_index(&self) -> bool {
        self.indexed_categories.is_some()
            || self.indexed_location_type.is_some()
            || self.indexed_related_to.is_some()
            || self.indexed_geo.is_some()
            || self.indexed_class.is_some()
    }

    /// Takes the Event's indexes out and leaves none in their place.
    pub(crate) fn take_indexes(&mut self) -> EventIndexes {
        EventIndexes {
            categories: self.indexed_categories.take(),
            location_type: self.indexed_location_type.take(),
            related_to: self.indexed_related_to.take(),
            geo: self.indexed_geo.take(),
            class: self.indexed_class.take(),
        }
    }

    pub fn parse_ical(uid: &str, input: &str) -> Result<Event, String> {
        EventProperties::from_str(input).and_then(|EventProperties(parsed_properties)| {
            let mut new_event = Event::new(String::from(uid));

            for parsed_property in parsed_properties {
                new_event.insert(parsed_property)?;
            }

            Ok(new_event)
        })
    }

    pub fn insert(&mut self, property: EventProperty) -> Result<&Self, String> {
        match property {
            EventProperty::UID(property) => {
                if self.uid != property {
                    return Err(format!(
                        "Inserted event UID: {} does not match existing UID: {}",
                        property.uid, self.uid.uid
                    ));
                }
            }

            EventProperty::LastModified(property) => {
                self.last_modified = property;
            }

            EventProperty::Class(_)
            | EventProperty::Geo(_)
            | EventProperty::Categories(_)
            | EventProperty::LocationType(_)
            | EventProperty::RelatedTo(_) => {
                self.indexed_properties.insert(property)?;
            }

            EventProperty::RRule(_)
            | EventProperty::ExRule(_)
            | EventProperty::DTStart(_)
            | EventProperty::DTEnd(_)
            | EventProperty::RDate(_)
            | EventProperty::ExDate(_)
            | EventProperty::Duration(_) => {
                self.schedule_properties.insert(property)?;
            }

            _ => {
                self.passive_properties.insert(property)?;
            }
        }

        Ok(self)
    }

    pub fn rebuild_indexed_categories(&mut self) -> Result<&mut Self, String> {
        self.indexed_categories = Some(InvertedEventIndex::<String>::new_from_event_categories(
            self,
        ));

        Ok(self)
    }

    pub fn rebuild_indexed_location_type(&mut self) -> Result<&mut Self, String> {
        self.indexed_location_type = Some(
            InvertedEventIndex::<String>::new_from_event_location_type(self),
        );

        Ok(self)
    }

    pub fn rebuild_indexed_related_to(&mut self) -> Result<&mut Self, String> {
        self.indexed_related_to =
            Some(InvertedEventIndex::<KeyValuePair>::new_from_event_related_to(self));

        Ok(self)
    }

    // TODO: Add tests...
    pub fn rebuild_indexed_geo(&mut self) -> Result<&mut Self, String> {
        self.indexed_geo = Some(InvertedEventIndex::<GeoPoint>::new_from_event_geo(self));

        Ok(self)
    }

    // TODO: Add tests...
    pub fn rebuild_indexed_class(&mut self) -> Result<&mut Self, String> {
        self.indexed_class = Some(InvertedEventIndex::<String>::new_from_event_class(self));

        Ok(self)
    }

    pub fn override_occurrence(
        &mut self,
        event_occurrence_override: &EventOccurrenceOverride,
        update_indexes: bool,
    ) -> Result<bool, String> {
        let Some(timestamp) = event_occurrence_override.get_dtstart_timestamp() else {
            return Err(String::from(
                "Expected event occurrence override to have dtstart defined.",
            ));
        };

        let replaced_override = self
            .overrides
            .insert(timestamp, event_occurrence_override.clone());

        // Only proceed with updating the indexes of the event if required.
        if !update_indexes {
            return Ok(true);
        }

        // The replaced Override's index exceptions would otherwise outlive it.
        if replaced_override.is_some() {
            self.remove_overrides_from_indexes(&[timestamp]);
        }

        if let Some(ref mut indexed_categories) = self.indexed_categories {
            if let Some(overridden_categories) = &event_occurrence_override
                .indexed_properties
                .extract_all_category_strings()
            {
                indexed_categories.insert_override(timestamp, overridden_categories);
            }
        } else {
            self.rebuild_indexed_categories()?;
        }

        if let Some(ref mut indexed_location_type) = self.indexed_location_type {
            if let Some(overridden_location_type) = &event_occurrence_override
                .indexed_properties
                .extract_all_location_type_strings()
            {
                indexed_location_type.insert_override(timestamp, overridden_location_type);
            }
        } else {
            self.rebuild_indexed_location_type()?;
        }

        if let Some(ref mut indexed_related_to) = self.indexed_related_to {
            if let Some(overridden_related_to_set) = &event_occurrence_override
                .indexed_properties
                .extract_all_related_to_key_value_pairs()
            {
                indexed_related_to.insert_override(timestamp, overridden_related_to_set);
            }
        } else {
            self.rebuild_indexed_related_to()?;
        }

        if let Some(ref mut indexed_geo) = self.indexed_geo {
            // Allow events with GEO defined to be overridden to make GEO blank (specific events online only).
            if event_occurrence_override.indexed_properties.geo.is_some() {
                if let Some(overridden_geo_point) = &event_occurrence_override
                    .indexed_properties
                    .extract_geo_point()
                {
                    // If a non-blank GEO property defined override is present, insert this.
                    indexed_geo.insert_override(
                        timestamp,
                        &HashSet::from([overridden_geo_point.to_owned()]),
                    );
                } else {
                    // If a blank GEO property defined override is present, insert the blank.
                    indexed_geo.insert_override(timestamp, &HashSet::from([]));
                }
            }
        } else {
            self.rebuild_indexed_geo()?;
        }

        if let Some(ref mut indexed_class) = self.indexed_class {
            if let Some(overridden_class) =
                &event_occurrence_override.indexed_properties.extract_class()
            {
                indexed_class
                    .insert_override(timestamp, &HashSet::from([overridden_class.clone()]));
            }
        } else {
            self.rebuild_indexed_class()?;
        }

        Ok(true)
    }

    pub fn remove_occurrence_override(
        &mut self,
        timestamp: i64,
        update_indexes: bool,
    ) -> Result<Option<EventOccurrenceOverride>, String> {
        let override_removed = self.overrides.remove(&timestamp);

        // Only proceed with updating the indexes of the event if required.
        if !update_indexes {
            return Ok(override_removed);
        }

        self.remove_overrides_from_indexes(&[timestamp]);
        self.build_missing_indexes();

        Ok(override_removed)
    }

    /// Reports whether any Override starts between the timestamps, inclusive.
    pub fn has_overrides_between(&self, from_timestamp: i64, until_timestamp: i64) -> bool {
        from_timestamp <= until_timestamp
            && self
                .overrides
                .range(from_timestamp..=until_timestamp)
                .next()
                .is_some()
    }

    // Removes the timestamps' exceptions from each built index, one pass per index.
    fn remove_overrides_from_indexes(&mut self, timestamps: &[i64]) {
        if let Some(indexed_categories) = self.indexed_categories.as_mut() {
            indexed_categories.remove_overrides(timestamps);
        }

        if let Some(indexed_location_type) = self.indexed_location_type.as_mut() {
            indexed_location_type.remove_overrides(timestamps);
        }

        if let Some(indexed_related_to) = self.indexed_related_to.as_mut() {
            indexed_related_to.remove_overrides(timestamps);
        }

        if let Some(indexed_geo) = self.indexed_geo.as_mut() {
            indexed_geo.remove_overrides(timestamps);
        }

        if let Some(indexed_class) = self.indexed_class.as_mut() {
            indexed_class.remove_overrides(timestamps);
        }
    }

    pub(crate) fn build_missing_indexes(&mut self) {
        if self.indexed_categories.is_none() {
            self.indexed_categories = Some(
                InvertedEventIndex::<String>::new_from_event_categories(self),
            );
        }

        if self.indexed_location_type.is_none() {
            self.indexed_location_type = Some(
                InvertedEventIndex::<String>::new_from_event_location_type(self),
            );
        }

        if self.indexed_related_to.is_none() {
            self.indexed_related_to =
                Some(InvertedEventIndex::<KeyValuePair>::new_from_event_related_to(self));
        }

        if self.indexed_geo.is_none() {
            self.indexed_geo = Some(InvertedEventIndex::<GeoPoint>::new_from_event_geo(self));
        }

        if self.indexed_class.is_none() {
            self.indexed_class = Some(InvertedEventIndex::<String>::new_from_event_class(self));
        }
    }

    pub fn is_last_occurrence_between(&self, lower: i64, upper: i64) -> Result<bool, String> {
        if lower > upper {
            let message = format!(
                "Lower bound value: {lower} cannot be greater than upper bound value: {upper}"
            );

            return Err(message);
        }

        if self.has_unbounded_rrule() {
            return Ok(false);
        }

        let mut result = false;

        let iter_from_lower = EventOccurrenceIterator::new(
            &self.schedule_properties,
            &self.overrides,
            None,
            Some(LowerBoundFilterCondition::GreaterEqualThan(
                FilterProperty::DtEnd(lower),
            )),
            None,
            None,
        )?;

        for occurrence in iter_from_lower {
            let (_dtstart, dtend, _override) = occurrence;

            if dtend > upper {
                result = false;

                break;
            } else {
                result = true;
            }
        }

        Ok(result)
    }

    // An RRULE with neither COUNT nor UNTIL repeats forever, so it has no last occurrence.
    fn has_unbounded_rrule(&self) -> bool {
        self.schedule_properties
            .parsed_rrule_set
            .as_ref()
            .is_some_and(|rrule_set| {
                rrule_set
                    .get_rrule()
                    .iter()
                    .any(|rrule| rrule.get_count().is_none() && rrule.get_until().is_none())
            })
    }
}

impl QueryableEntity for Event {
    fn get_uid(&self) -> String {
        self.uid.uid.to_string()
    }

    fn build_result_ordering(&self, ordering_condition: &OrderingCondition) -> QueryResultOrdering {
        ordering_condition.build_result_ordering_for_event(self)
    }
}

impl ICalendarComponent for Event {
    fn to_content_line_set_with_context(
        &self,
        context: Option<&RenderingContext>,
    ) -> BTreeSet<ContentLine> {
        let mut serializable_properties: BTreeSet<ContentLine> = BTreeSet::new();

        serializable_properties.insert(self.uid.to_content_line_with_context(context));
        serializable_properties.insert(self.last_modified.to_content_line_with_context(context));

        if let Some(rrule_property) = &self.schedule_properties.rrule {
            serializable_properties.insert(rrule_property.to_content_line_with_context(context));
        }

        if let Some(exrule_property) = &self.schedule_properties.exrule {
            serializable_properties.insert(exrule_property.to_content_line_with_context(context));
        }

        if let Some(rdates_properties) = &self.schedule_properties.rdates {
            for rdate_property in rdates_properties {
                serializable_properties
                    .insert(rdate_property.to_content_line_with_context(context));
            }
        }

        if let Some(exdates_properties) = &self.schedule_properties.exdates {
            for exdate_property in exdates_properties {
                serializable_properties
                    .insert(exdate_property.to_content_line_with_context(context));
            }
        }

        if let Some(duration_property) = &self.schedule_properties.duration {
            serializable_properties.insert(duration_property.to_content_line_with_context(context));
        }

        if let Some(dtstart_property) = &self.schedule_properties.dtstart {
            serializable_properties.insert(dtstart_property.to_content_line_with_context(context));
        }

        if let Some(dtend_property) = &self.schedule_properties.dtend {
            serializable_properties.insert(dtend_property.to_content_line_with_context(context));
        }

        if let Some(geo_property) = &self.indexed_properties.geo {
            serializable_properties.insert(geo_property.to_content_line_with_context(context));
        }

        if let Some(location_type_property) = &self.indexed_properties.location_type {
            serializable_properties
                .insert(location_type_property.to_content_line_with_context(context));
        }

        if let Some(class_property) = &self.indexed_properties.class {
            serializable_properties.insert(class_property.to_content_line_with_context(context));
        }

        if let Some(related_to_properties) = &self.indexed_properties.related_to {
            for related_to_property in related_to_properties {
                serializable_properties
                    .insert(related_to_property.to_content_line_with_context(context));
            }
        }

        if let Some(categories_properties) = &self.indexed_properties.categories {
            for categories_property in categories_properties {
                serializable_properties
                    .insert(categories_property.to_content_line_with_context(context));
            }
        }

        for passive_property in &self.passive_properties.properties {
            serializable_properties.insert(passive_property.to_content_line_with_context(context));
        }

        serializable_properties
    }
}

#[cfg(test)]
mod test {
    use super::*;

    use crate::IndexedConclusion;

    use crate::testing::macros::build_property_from_ical;
    use crate::testing::utils::{build_event_from_ical, build_event_override_from_ical};

    use std::collections::{BTreeMap, BTreeSet, HashSet};

    use std::str::FromStr;

    use redical_ical::properties::{CategoriesProperty, LastModifiedProperty};

    use crate::{IndexedProperties, PassiveProperties, ScheduleProperties};

    use pretty_assertions_sorted::assert_eq;

    use chrono::DateTime;

    #[test]
    fn test_indexed_categories() {
        let event = Event {
            uid: String::from("event_UID").into(),
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),

            schedule_properties: ScheduleProperties {
                rrule: None,
                exrule: None,
                rdates: None,
                exdates: None,
                duration: None,
                dtstart: None,
                dtend: None,
                parsed_rrule_set: None,
            },

            indexed_properties: IndexedProperties {
                geo: None,
                class: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::from([build_property_from_ical!(
                    CategoriesProperty,
                    "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE"
                )])),
            },

            passive_properties: PassiveProperties {
                properties: BTreeSet::new(),
            },

            overrides: BTreeMap::from([
                // Override 100 has all event categories plus CATEGORY_FOUR
                (
                    100,
                    EventOccurrenceOverride {
                        last_modified: build_property_from_ical!(
                            LastModifiedProperty,
                            "LAST-MODIFIED:20201230T173000Z"
                        ),
                        indexed_properties: IndexedProperties {
                            geo: None,
                            related_to: None,
                            location_type: None,
                            categories: Some(HashSet::from([build_property_from_ical!(
                                CategoriesProperty,
                                "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE,CATEGORY_FOUR"
                            )])),
                            class: None,
                        },
                        passive_properties: PassiveProperties::new(),
                        dtstart: None,
                        dtend: None,
                        duration: None,
                    },
                ),
                // Override 200 has only some event categories (missing CATEGORY_THREE)
                (
                    200,
                    EventOccurrenceOverride {
                        last_modified: build_property_from_ical!(
                            LastModifiedProperty,
                            "LAST-MODIFIED:20201230T173000Z"
                        ),
                        indexed_properties: IndexedProperties {
                            geo: None,
                            related_to: None,
                            location_type: None,
                            categories: Some(HashSet::from([build_property_from_ical!(
                                CategoriesProperty,
                                "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO"
                            )])),
                            class: None,
                        },
                        passive_properties: PassiveProperties::new(),
                        dtstart: None,
                        dtend: None,
                        duration: None,
                    },
                ),
                // Override 300 has no overridden categories
                (
                    300,
                    EventOccurrenceOverride {
                        last_modified: build_property_from_ical!(
                            LastModifiedProperty,
                            "LAST-MODIFIED:20201230T173000Z"
                        ),
                        indexed_properties: IndexedProperties::new(),
                        passive_properties: PassiveProperties::new(),
                        dtstart: None,
                        dtend: None,
                        duration: None,
                    },
                ),
                // Override 400 has removed all categories
                (
                    400,
                    EventOccurrenceOverride {
                        last_modified: build_property_from_ical!(
                            LastModifiedProperty,
                            "LAST-MODIFIED:20201230T173000Z"
                        ),
                        indexed_properties: IndexedProperties {
                            geo: None,
                            related_to: None,
                            location_type: None,
                            categories: Some(HashSet::new()),
                            class: None,
                        },
                        passive_properties: PassiveProperties::new(),
                        dtstart: None,
                        dtend: None,
                        duration: None,
                    },
                ),
                // Override 500 has no base event categories, but does have CATEGORY_FOUR
                (
                    500,
                    EventOccurrenceOverride {
                        last_modified: build_property_from_ical!(
                            LastModifiedProperty,
                            "LAST-MODIFIED:20201230T173000Z"
                        ),
                        indexed_properties: IndexedProperties {
                            geo: None,
                            related_to: None,
                            location_type: None,
                            categories: Some(HashSet::from([build_property_from_ical!(
                                CategoriesProperty,
                                "CATEGORIES:CATEGORY_FOUR"
                            )])),
                            class: None,
                        },
                        passive_properties: PassiveProperties::new(),
                        dtstart: None,
                        dtend: None,
                        duration: None,
                    },
                ),
            ]),
            indexed_categories: None,
            indexed_location_type: None,
            indexed_related_to: None,
            indexed_geo: None,
            indexed_class: None,
        };

        let mut indexed_categories =
            InvertedEventIndex::<String>::new_from_event_categories(&event);

        assert_eq!(
            indexed_categories,
            InvertedEventIndex {
                terms: HashMap::from([
                    (
                        String::from("CATEGORY_ONE"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 500]))),
                    ),
                    (
                        String::from("CATEGORY_TWO"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 500]))),
                    ),
                    (
                        String::from("CATEGORY_THREE"),
                        IndexedConclusion::Include(Some(HashSet::from([200, 400, 500]))),
                    ),
                    (
                        String::from("CATEGORY_FOUR"),
                        IndexedConclusion::Exclude(Some(HashSet::from([100, 500]))),
                    ),
                ])
            }
        );

        indexed_categories.insert_override(
            600,
            &HashSet::from([String::from("CATEGORY_ONE"), String::from("CATEGORY_FIVE")]),
        );

        assert_eq!(
            indexed_categories,
            InvertedEventIndex {
                terms: HashMap::from([
                    (
                        String::from("CATEGORY_ONE"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 500]))),
                    ),
                    (
                        String::from("CATEGORY_TWO"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 500, 600]))),
                    ),
                    (
                        String::from("CATEGORY_THREE"),
                        IndexedConclusion::Include(Some(HashSet::from([200, 400, 500, 600]))),
                    ),
                    (
                        String::from("CATEGORY_FOUR"),
                        IndexedConclusion::Exclude(Some(HashSet::from([100, 500]))),
                    ),
                    (
                        String::from("CATEGORY_FIVE"),
                        IndexedConclusion::Exclude(Some(HashSet::from([600]))),
                    ),
                ])
            }
        );

        indexed_categories.remove_overrides(&[100]);

        assert_eq!(
            indexed_categories,
            InvertedEventIndex {
                terms: HashMap::from([
                    (
                        String::from("CATEGORY_ONE"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 500]))),
                    ),
                    (
                        String::from("CATEGORY_TWO"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 500, 600]))),
                    ),
                    (
                        String::from("CATEGORY_THREE"),
                        IndexedConclusion::Include(Some(HashSet::from([200, 400, 500, 600]))),
                    ),
                    (
                        String::from("CATEGORY_FOUR"),
                        IndexedConclusion::Exclude(Some(HashSet::from([500]))),
                    ),
                    (
                        String::from("CATEGORY_FIVE"),
                        IndexedConclusion::Exclude(Some(HashSet::from([600]))),
                    ),
                ])
            }
        );

        indexed_categories.remove_overrides(&[500]);

        assert_eq!(
            indexed_categories,
            InvertedEventIndex {
                terms: HashMap::from([
                    (
                        String::from("CATEGORY_ONE"),
                        IndexedConclusion::Include(Some(HashSet::from([400]))),
                    ),
                    (
                        String::from("CATEGORY_TWO"),
                        IndexedConclusion::Include(Some(HashSet::from([400, 600]))),
                    ),
                    (
                        String::from("CATEGORY_THREE"),
                        IndexedConclusion::Include(Some(HashSet::from([200, 400, 600]))),
                    ),
                    (
                        String::from("CATEGORY_FIVE"),
                        IndexedConclusion::Exclude(Some(HashSet::from([600]))),
                    ),
                ])
            }
        );
    }

    #[test]
    fn test_parse_ical() {
        let ical: &str = "DESCRIPTION;ALTREP=\"cid:part1.0001@example.org\":The Fall'98 Wild Wizards Conference - - Las Vegas\\, NV\\, USA RRULE:FREQ=WEEKLY;UNTIL=20211231T183000Z;INTERVAL=1;BYDAY=TU,TH CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,\"CATEGORY (THREE)\" LAST-MODIFIED:20201230T173000Z";

        assert_eq!(
            Event::parse_ical("event_UID", ical).unwrap(),
            Event {
                uid: String::from("event_UID").into(),
                last_modified: build_property_from_ical!(LastModifiedProperty, "LAST-MODIFIED:20201230T173000Z"),

                schedule_properties: ScheduleProperties {
                    rrule: Some(build_property_from_ical!(RRuleProperty, "RRULE:FREQ=WEEKLY;UNTIL=20211231T183000Z;INTERVAL=1;BYDAY=TU,TH")),
                    exrule: None,
                    rdates: None,
                    exdates: None,
                    duration: None,
                    dtstart: None,
                    dtend: None,
                    parsed_rrule_set: None,
                },

                indexed_properties: IndexedProperties {
                    geo: None,
                    class: None,
                    location_type: None,
                    categories: Some(HashSet::from([build_property_from_ical!(CategoriesProperty, "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,\"CATEGORY (THREE)\"")])),
                    related_to: None,
                },

                passive_properties: PassiveProperties {
                    properties: BTreeSet::from([build_property_from_ical!(PassiveProperty, "DESCRIPTION;ALTREP=\"cid:part1.0001@example.org\":The Fall'98 Wild Wizards Conference - - Las Vegas\\, NV\\, USA")]),
                },

                overrides: BTreeMap::new(),
                indexed_categories: None,
                indexed_location_type: None,
                indexed_related_to: None,
                indexed_geo: None,
                indexed_class: None,
            }
        );
    }

    #[test]
    fn test_build_parsed_rrule_set() {
        let ical: &str = "RRULE:FREQ=WEEKLY;UNTIL=20211231T183000Z;INTERVAL=1;BYDAY=TU,TH DTSTART:16010101T020000 LAST-MODIFIED:20201230T173000Z";

        let mut parsed_event = Event::parse_ical("event_UID", ical).unwrap();

        assert_eq!(
            parsed_event,
            Event {
                uid: String::from("event_UID").into(),
                last_modified: build_property_from_ical!(
                    LastModifiedProperty,
                    "LAST-MODIFIED:20201230T173000Z"
                ),

                schedule_properties: ScheduleProperties {
                    rrule: Some(build_property_from_ical!(
                        RRuleProperty,
                        "RRULE:FREQ=WEEKLY;UNTIL=20211231T183000Z;INTERVAL=1;BYDAY=TU,TH"
                    )),
                    exrule: None,
                    rdates: None,
                    exdates: None,
                    duration: None,
                    dtstart: Some(build_property_from_ical!(
                        DTStartProperty,
                        "DTSTART:16010101T020000"
                    )),
                    dtend: None,
                    parsed_rrule_set: None,
                },

                indexed_properties: IndexedProperties::new(),

                passive_properties: PassiveProperties::new(),

                overrides: BTreeMap::new(),
                indexed_categories: None,
                indexed_location_type: None,
                indexed_related_to: None,
                indexed_geo: None,
                indexed_class: None,
            }
        );

        assert!(parsed_event
            .schedule_properties
            .build_parsed_rrule_set()
            .is_ok());

        let ical: &str = "RRULE:FREQ=WEEKLY;UNTIL=20211231T183000Z;INTERVAL=1;BYDAY=TU,TH LAST-MODIFIED:20201230T173000Z";

        let mut parsed_event = Event::parse_ical("event_UID", ical).unwrap();

        assert_eq!(
            parsed_event,
            Event {
                uid: String::from("event_UID").into(),
                last_modified: build_property_from_ical!(
                    LastModifiedProperty,
                    "LAST-MODIFIED:20201230T173000Z"
                ),

                schedule_properties: ScheduleProperties {
                    rrule: Some(build_property_from_ical!(
                        RRuleProperty,
                        "RRULE:FREQ=WEEKLY;UNTIL=20211231T183000Z;INTERVAL=1;BYDAY=TU,TH"
                    )),
                    exrule: None,
                    rdates: None,
                    exdates: None,
                    duration: None,
                    dtstart: None,
                    dtend: None,
                    parsed_rrule_set: None,
                },

                indexed_properties: IndexedProperties::new(),

                passive_properties: PassiveProperties::new(),

                overrides: BTreeMap::new(),
                indexed_categories: None,
                indexed_location_type: None,
                indexed_geo: None,
                indexed_related_to: None,
                indexed_class: None,
            }
        );

        assert!(parsed_event
            .schedule_properties
            .build_parsed_rrule_set()
            .is_err());
    }

    #[test]
    fn test_occurrence_override_insertion_and_deletion() {
        let ical: &str =
            "RRULE:FREQ=WEEKLY;UNTIL=20210331T183000Z;INTERVAL=1;BYDAY=TU DTSTART:20201231T183000Z LAST-MODIFIED:20201230T173000Z";

        let mut parsed_event = Event::parse_ical("event_UID", ical).unwrap();

        let event_occurrence_override = EventOccurrenceOverride {
            last_modified: build_property_from_ical!(LastModifiedProperty, "LAST-MODIFIED:20201230T173000Z"),
            indexed_properties: IndexedProperties {
                geo: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::from([build_property_from_ical!(CategoriesProperty, "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE")])),
                class: None,
            },
            passive_properties: PassiveProperties {
                properties: BTreeSet::from([build_property_from_ical!(PassiveProperty, "DESCRIPTION;ALTREP=\"cid:part1.0001@example.org\":The Fall'98 Wild Wizards Conference - - Las Vegas\\, NV\\, USA")]),
            },
            dtstart: Some(build_property_from_ical!(DTStartProperty, "DTSTART:20210112T183000Z")),
            dtend: None,
            duration: None,
        };

        assert_eq!(
            parsed_event.override_occurrence(&event_occurrence_override, true),
            Ok(true,)
        );

        assert_eq!(
            parsed_event,
            Event {
                uid: String::from("event_UID").into(),
                last_modified: build_property_from_ical!(LastModifiedProperty, "LAST-MODIFIED:20201230T173000Z"),

                schedule_properties: ScheduleProperties {
                    rrule: Some(build_property_from_ical!(RRuleProperty, "RRULE:FREQ=WEEKLY;UNTIL=20210331T183000Z;INTERVAL=1;BYDAY=TU")),
                    exrule: None,
                    rdates: None,
                    exdates: None,
                    duration: None,
                    dtstart: Some(build_property_from_ical!(DTStartProperty, "DTSTART:20201231T183000Z")),
                    dtend: None,
                    parsed_rrule_set: None,
                },

                indexed_properties: IndexedProperties::new(),

                passive_properties: PassiveProperties::new(),

                overrides: BTreeMap::from([
                    (
                        1610476200,
                        EventOccurrenceOverride {
                            last_modified: build_property_from_ical!(LastModifiedProperty, "LAST-MODIFIED:20201230T173000Z"),
                            indexed_properties: IndexedProperties {
                                geo: None,
                                related_to: None,
                                location_type: None,
                                categories: Some(HashSet::from([build_property_from_ical!(CategoriesProperty, "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE")])),
                                class: None,
                            },
                            passive_properties: PassiveProperties {
                                properties: BTreeSet::from([build_property_from_ical!(PassiveProperty, "DESCRIPTION;ALTREP=\"cid:part1.0001@example.org\":The Fall'98 Wild Wizards Conference - - Las Vegas\\, NV\\, USA")]),
                            },
                            dtstart: Some(build_property_from_ical!(DTStartProperty, "DTSTART:20210112T183000Z")),
                            dtend: None,
                            duration: None,
                        }
                    )
                ]),
                indexed_categories:  Some(
                    InvertedEventIndex {
                        terms: HashMap::from([
                                        (
                                            String::from("CATEGORY_ONE"),
                                            IndexedConclusion::Exclude(Some(HashSet::from([1610476200]))),
                                        ),
                                        (
                                            String::from("CATEGORY_TWO"),
                                            IndexedConclusion::Exclude(Some(HashSet::from([1610476200]))),
                                        ),
                                        (
                                            String::from("CATEGORY_THREE"),
                                            IndexedConclusion::Exclude(Some(HashSet::from([1610476200]))),
                                        ),
                                    ])
                    }
                ),
                indexed_location_type:  Some(
                    InvertedEventIndex {
                        terms: HashMap::from([])
                    }
                ),
                indexed_related_to:  Some(
                    InvertedEventIndex {
                        terms: HashMap::from([])
                    }
                ),
                indexed_geo:         Some(
                    InvertedEventIndex {
                        terms: HashMap::from([])
                    }
                ),
                indexed_class:       Some(
                    InvertedEventIndex {
                        terms: HashMap::from([])
                    }
                ),
            },
        );

        // Assert returns Ok(Some(EventOccurrenceOverride { ... })) if actually removed existing override.
        assert_eq!(
            parsed_event.remove_occurrence_override(1610476200, true),
            Ok(
                Some(
                    EventOccurrenceOverride {
                        last_modified: build_property_from_ical!(LastModifiedProperty, "LAST-MODIFIED:20201230T173000Z"),
                        indexed_properties: IndexedProperties {
                            geo: None,
                            related_to: None,
                            location_type: None,
                            categories: Some(HashSet::from([build_property_from_ical!(CategoriesProperty, "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE")])),
                            class: None,
                        },
                        passive_properties: PassiveProperties {
                            properties: BTreeSet::from([build_property_from_ical!(PassiveProperty, "DESCRIPTION;ALTREP=\"cid:part1.0001@example.org\":The Fall'98 Wild Wizards Conference - - Las Vegas\\, NV\\, USA")]),
                        },
                        dtstart: Some(build_property_from_ical!(DTStartProperty, "DTSTART:20210112T183000Z")),
                        dtend: None,
                        duration: None,
                    }
                )
            )
        );

        // Assert override now no longer present in the Event.
        assert_eq!(
            parsed_event,
            Event {
                uid: String::from("event_UID").into(),
                last_modified: build_property_from_ical!(
                    LastModifiedProperty,
                    "LAST-MODIFIED:20201230T173000Z"
                ),

                schedule_properties: ScheduleProperties {
                    rrule: Some(build_property_from_ical!(
                        RRuleProperty,
                        "RRULE:FREQ=WEEKLY;UNTIL=20210331T183000Z;INTERVAL=1;BYDAY=TU"
                    )),
                    exrule: None,
                    rdates: None,
                    exdates: None,
                    duration: None,
                    dtstart: Some(build_property_from_ical!(
                        DTStartProperty,
                        "DTSTART:20201231T183000Z"
                    )),
                    dtend: None,
                    parsed_rrule_set: None,
                },

                indexed_properties: IndexedProperties::new(),

                passive_properties: PassiveProperties::new(),

                overrides: BTreeMap::new(),
                indexed_categories: Some(InvertedEventIndex::default()),
                indexed_location_type: Some(InvertedEventIndex::default()),
                indexed_related_to: Some(InvertedEventIndex::default()),
                indexed_geo: Some(InvertedEventIndex::default()),
                indexed_class: Some(InvertedEventIndex::default()),
            }
        );

        // Assert returns Ok(false) if the override did not exist and nothing was removed.
        assert_eq!(
            parsed_event.remove_occurrence_override(1610476200, true),
            Ok(None),
        );
    }

    #[test]
    fn test_related_to() {
        let ical: &str = "RELATED-TO:ParentUID_One RELATED-TO;RELTYPE=PARENT:ParentUID_Two RELATED-TO;RELTYPE=CHILD:ChildUID LAST-MODIFIED:20201230T173000Z";

        assert!(Event::parse_ical("event_UID", ical).is_ok());

        let ical: &str = "RELATED-TO;RELTYPE=X-IDX-CAL:redical//IndexedCalendar_One RELATED-TO;RELTYPE=X-IDX-CAL:redical//IndexedCalendar_Two RELATED-TO:ParentUID_One RELATED-TO;RELTYPE=PARENT:ParentUID_Two RELATED-TO;RELTYPE=CHILD:ChildUID LAST-MODIFIED:20201230T173000Z";

        let parsed_event = Event::parse_ical("event_UID", ical).unwrap();

        assert_eq!(
            parsed_event,
            Event {
                uid: String::from("event_UID").into(),
                last_modified: build_property_from_ical!(
                    LastModifiedProperty,
                    "LAST-MODIFIED:20201230T173000Z"
                ),

                schedule_properties: ScheduleProperties {
                    rrule: None,
                    exrule: None,
                    rdates: None,
                    exdates: None,
                    duration: None,
                    dtstart: None,
                    dtend: None,
                    parsed_rrule_set: None,
                },

                indexed_properties: IndexedProperties {
                    geo: None,
                    class: None,
                    related_to: Some(HashSet::from([
                        build_property_from_ical!(
                            RelatedToProperty,
                            "RELATED-TO;RELTYPE=X-IDX-CAL:redical//IndexedCalendar_One"
                        ),
                        build_property_from_ical!(
                            RelatedToProperty,
                            "RELATED-TO;RELTYPE=X-IDX-CAL:redical//IndexedCalendar_Two"
                        ),
                        build_property_from_ical!(RelatedToProperty, "RELATED-TO:ParentUID_One"),
                        build_property_from_ical!(
                            RelatedToProperty,
                            "RELATED-TO;RELTYPE=PARENT:ParentUID_Two"
                        ),
                        build_property_from_ical!(
                            RelatedToProperty,
                            "RELATED-TO;RELTYPE=CHILD:ChildUID"
                        ),
                    ])),
                    location_type: None,
                    categories: None
                },

                passive_properties: PassiveProperties::new(),

                overrides: BTreeMap::new(),
                indexed_categories: None,
                indexed_location_type: None,
                indexed_related_to: None,
                indexed_geo: None,
                indexed_class: None,
            }
        );
    }

    // Override 100 has all event categories plus CATEGORY_FOUR
    fn build_event_occurrence_override_100() -> EventOccurrenceOverride {
        EventOccurrenceOverride {
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),
            indexed_properties: IndexedProperties {
                geo: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::from([build_property_from_ical!(
                    CategoriesProperty,
                    "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE,CATEGORY_FOUR"
                )])),
                class: None,
            },
            passive_properties: PassiveProperties::new(),
            dtstart: None,
            dtend: None,
            duration: None,
        }
    }

    // Override 200 has only some event categories (missing CATEGORY_THREE)
    fn build_event_occurrence_override_200() -> EventOccurrenceOverride {
        EventOccurrenceOverride {
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),
            indexed_properties: IndexedProperties {
                geo: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::from([build_property_from_ical!(
                    CategoriesProperty,
                    "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO"
                )])),
                class: None,
            },
            passive_properties: PassiveProperties::new(),
            dtstart: None,
            dtend: None,
            duration: None,
        }
    }

    // Override 300 has no overridden categories
    fn build_event_occurrence_override_300() -> EventOccurrenceOverride {
        EventOccurrenceOverride {
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),
            indexed_properties: IndexedProperties::new(),
            passive_properties: PassiveProperties::new(),
            dtstart: None,
            dtend: None,
            duration: None,
        }
    }

    // Override 400 has removed all categories
    fn build_event_occurrence_override_400() -> EventOccurrenceOverride {
        EventOccurrenceOverride {
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),
            indexed_properties: IndexedProperties {
                geo: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::new()),
                class: None,
            },
            passive_properties: PassiveProperties::new(),
            dtstart: None,
            dtend: None,
            duration: None,
        }
    }

    // Override 500 has no base event categories, but does have CATEGORY_FOUR
    fn build_event_occurrence_override_500() -> EventOccurrenceOverride {
        EventOccurrenceOverride {
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),
            indexed_properties: IndexedProperties {
                geo: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::from([build_property_from_ical!(
                    CategoriesProperty,
                    "CATEGORIES:CATEGORY_FOUR"
                )])),
                class: None,
            },
            passive_properties: PassiveProperties::new(),
            dtstart: None,
            dtend: None,
            duration: None,
        }
    }

    fn build_event() -> Event {
        Event {
            uid: String::from("event_UID").into(),
            last_modified: build_property_from_ical!(
                LastModifiedProperty,
                "LAST-MODIFIED:20201230T173000Z"
            ),

            schedule_properties: ScheduleProperties {
                rrule: None,
                exrule: None,
                rdates: None,
                exdates: None,
                duration: None,
                dtstart: None,
                dtend: None,
                parsed_rrule_set: None,
            },

            indexed_properties: IndexedProperties {
                geo: None,
                class: None,
                related_to: None,
                location_type: None,
                categories: Some(HashSet::from([build_property_from_ical!(
                    CategoriesProperty,
                    "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO,CATEGORY_THREE"
                )])),
            },

            passive_properties: PassiveProperties {
                properties: BTreeSet::new(),
            },

            overrides: BTreeMap::from([
                (100, build_event_occurrence_override_100()), // Override 100 has all event categories plus CATEGORY_FOUR
                (200, build_event_occurrence_override_200()), // Override 200 has only some event categories (missing CATEGORY_THREE)
                (300, build_event_occurrence_override_300()), // Override 300 has no overridden categories
                (400, build_event_occurrence_override_400()), // Override 400 has removed all categories
                (500, build_event_occurrence_override_500()), // Override 500 has no base event categories, but does have CATEGORY_FOUR
            ]),
            indexed_categories: None,
            indexed_location_type: None,
            indexed_related_to: None,
            indexed_geo: None,
            indexed_class: None,
        }
    }

    #[test]
    fn test_passive_properties_extract_properties_grouped_by_name() {
        let passive_properties = PassiveProperties {
            properties: BTreeSet::from([
                build_property_from_ical!(PassiveProperty, "DESCRIPTION:Description text."),
                build_property_from_ical!(PassiveProperty, "SUMMARY:Summary text."),
                build_property_from_ical!(PassiveProperty, "IMAGE:Image one."),
                build_property_from_ical!(PassiveProperty, "IMAGE:Image two."),
                build_property_from_ical!(PassiveProperty, "X-SINGLE-PROP:X single prop text."),
                build_property_from_ical!(PassiveProperty, "X-MULTI-PROP:X multi prop one text."),
                build_property_from_ical!(PassiveProperty, "X-MULTI-PROP:X multi prop two text."),
            ]),
        };

        assert_eq!(
            passive_properties.extract_properties_grouped_by_name(),
            HashMap::from([
                (
                    String::from("DESCRIPTION"),
                    vec![build_property_from_ical!(
                        PassiveProperty,
                        "DESCRIPTION:Description text."
                    ),],
                ),
                (
                    String::from("SUMMARY"),
                    vec![build_property_from_ical!(
                        PassiveProperty,
                        "SUMMARY:Summary text."
                    ),],
                ),
                (
                    String::from("IMAGE"),
                    vec![
                        build_property_from_ical!(PassiveProperty, "IMAGE:Image one."),
                        build_property_from_ical!(PassiveProperty, "IMAGE:Image two."),
                    ],
                ),
                (
                    String::from("X-SINGLE-PROP"),
                    vec![build_property_from_ical!(
                        PassiveProperty,
                        "X-SINGLE-PROP:X single prop text."
                    ),],
                ),
                (
                    String::from("X-MULTI-PROP"),
                    vec![
                        build_property_from_ical!(
                            PassiveProperty,
                            "X-MULTI-PROP:X multi prop one text."
                        ),
                        build_property_from_ical!(
                            PassiveProperty,
                            "X-MULTI-PROP:X multi prop two text."
                        ),
                    ],
                ),
            ]),
        );
    }

    #[test]
    fn test_is_last_occurrence_between_validation() {
        let event = build_event();

        assert!(event.is_last_occurrence_between(1000, 2000).is_ok());
        assert!(event.is_last_occurrence_between(2000, 100000).is_ok());

        assert_eq!(
            event.is_last_occurrence_between(125, 120),
            Err(String::from(
                "Lower bound value: 125 cannot be greater than upper bound value: 120"
            )),
        );
    }

    #[test]
    fn test_is_last_occurrence_between_with_no_rrule() {
        let lower = DateTime::parse_from_rfc2822("1 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();
        let upper = DateTime::parse_from_rfc2822("2 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();

        // When no RRULE is set, then a single RDATE is added to the RRULE_SET via
        // ScheduleProperties::parse_rrule()
        let mut event = Event::new(String::from("EVENT_UID"));

        // When the RDATE is before `lower`
        let rrule_set = "DTSTART:20241225T090000Z\nRDATE:20241225T090000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // When the RDATE is after `upper`
        let rrule_set = "DTSTART:20250103T090000Z\nRDATE:20250103T090000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // When the RDATE is between `lower` and `upper`
        let rrule_set = "DTSTART:20250101T093000Z\nRDATE:20250101T093000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(event.is_last_occurrence_between(lower, upper).unwrap());
    }

    #[test]
    fn test_is_last_occurrence_between_with_rrule() {
        let lower = DateTime::parse_from_rfc2822("1 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();
        let upper = DateTime::parse_from_rfc2822("2 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();

        let mut event = Event::new(String::from("EVENT_UID"));

        // And last extrapolated date can't be calculated
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And the RRULE starts long before `lower`, so walking it would take too long
        let rrule_set = "DTSTART:19700101T000000Z\nRRULE:FREQ=SECONDLY"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // USING COUNT

        // And last extrapolated date is before `lower`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;COUNT=7"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And last extrapolated date is after `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;COUNT=50"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And last extrapolated date is between `lower` and `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;COUNT=8"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(event.is_last_occurrence_between(lower, upper).unwrap());

        // And last extrapolated date is between `lower` and `upper` but excluded
        let rrule_set =
            "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;COUNT=8\nEXDATE:20250101T090000Z"
                .parse()
                .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // USING UNTIL

        // And last extrapolated date is before `lower`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;UNTIL=20241231T130000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And last extrapolated date is after `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;UNTIL=20250103T090000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And last extrapolated date is between `lower` and `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;UNTIL=20250101T140000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(event.is_last_occurrence_between(lower, upper).unwrap());

        // And last extrapolated date is between `lower` and `upper` but excluded
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;UNTIL=20250101T140000Z\nEXDATE:20250101T090000Z".parse().unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());
    }

    #[test]
    fn test_is_last_occurrence_between_with_unbounded_rrule() {
        let lower = DateTime::parse_from_rfc2822("1 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();
        let upper = DateTime::parse_from_rfc2822("2 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();

        let mut event = Event::new(String::from("EVENT_UID"));

        // And an RDATE falls between `lower` and `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY\nRDATE:20250101T093000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And EXDATEs remove the occurrences just after `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY\nEXDATE:20250102T090000Z,20250103T090000Z,20250104T090000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And a second RRULE is bounded by COUNT, with its last occurrence between `lower` and `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;COUNT=8\nRRULE:FREQ=WEEKLY"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And a second RRULE is bounded by UNTIL, with its last occurrence between `lower` and `upper`
        let rrule_set =
            "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;UNTIL=20250101T140000Z\nRRULE:FREQ=WEEKLY"
                .parse()
                .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());

        // And an EXRULE removes every occurrence. Walking this set would run to the year 10000
        // before giving up, so this also checks the early return.
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY\nEXRULE:FREQ=DAILY"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(!event.is_last_occurrence_between(lower, upper).unwrap());
    }

    #[test]
    fn test_is_last_occurrence_between_with_bounded_rrule_walks_occurrences() {
        let lower = DateTime::parse_from_rfc2822("1 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();
        let upper = DateTime::parse_from_rfc2822("2 Jan 2025 09:00:00 +0000")
            .unwrap()
            .timestamp();

        let mut event = Event::new(String::from("EVENT_UID"));

        // And the last occurrence of the COUNT-bounded RRULE falls between `lower` and `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;COUNT=8"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(event.is_last_occurrence_between(lower, upper).unwrap());

        // And the last occurrence of the UNTIL-bounded RRULE falls between `lower` and `upper`
        let rrule_set = "DTSTART:20241225T090000Z\nRRULE:FREQ=DAILY;UNTIL=20250101T140000Z"
            .parse()
            .unwrap();
        event.schedule_properties.parsed_rrule_set = Some(rrule_set);
        assert!(event.is_last_occurrence_between(lower, upper).unwrap());
    }

    fn event_with_overrides_added_one_at_a_time() -> Event {
        let mut event = build_event_from_ical(
            "EVENT_UID",
            vec![
                "DTSTART:20201231T160000Z",
                "RRULE:FREQ=WEEKLY;INTERVAL=1",
                "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO",
                "LOCATION-TYPE:IN-PERSON",
                "RELATED-TO;RELTYPE=PARENT:PARENT_UID",
                "GEO:51.5;-0.1",
                "CLASS:PUBLIC",
            ],
        );

        let overrides = [
            (
                "20210107T160000Z",
                vec![
                    "CATEGORIES:CATEGORY_ONE,CATEGORY_THREE",
                    "LOCATION-TYPE:ONLINE",
                    "RELATED-TO;RELTYPE=X-BOOKED:BOOKED_ONE",
                    "GEO:52.5;-1.1",
                    "CLASS:PRIVATE",
                ],
            ),
            (
                "20210114T160000Z",
                vec![
                    "CATEGORIES:CATEGORY_THREE",
                    "RELATED-TO;RELTYPE=PARENT:PARENT_UID",
                    "RELATED-TO;RELTYPE=X-BOOKED:BOOKED_TWO",
                    "GEO:;",
                ],
            ),
            ("20210121T160000Z", vec!["SUMMARY:Only a passive property"]),
            (
                "20210128T160000Z",
                vec![
                    "CATEGORIES:CATEGORY_ONE,CATEGORY_TWO",
                    "LOCATION-TYPE:IN-PERSON,ONLINE",
                    "GEO:52.5;-1.1",
                    "CLASS:PRIVATE",
                ],
            ),
        ];

        for (dtstart, override_ical_parts) in overrides {
            event
                .override_occurrence(
                    &build_event_override_from_ical(dtstart, override_ical_parts),
                    true,
                )
                .unwrap();
        }

        event
    }

    #[test]
    fn rebuilt_indexes_equal_indexes_built_one_override_at_a_time() {
        let event = event_with_overrides_added_one_at_a_time();

        let mut rebuilt = event.clone();

        rebuilt.validate_and_rebuild_indexes().unwrap();

        assert_eq!(event.overrides.len(), 4);
        assert_eq!(rebuilt.indexed_categories, event.indexed_categories);
        assert_eq!(rebuilt.indexed_location_type, event.indexed_location_type);
        assert_eq!(rebuilt.indexed_related_to, event.indexed_related_to);
        assert_eq!(rebuilt.indexed_geo, event.indexed_geo);
        assert_eq!(rebuilt.indexed_class, event.indexed_class);
    }
}
