//! Wire compatibility between two versions of the protos (G10).

use std::collections::BTreeMap;

use prost_types::{DescriptorProto, EnumDescriptorProto, FileDescriptorSet};

/// Input, output, client stream, server stream.
type Shape<'a> = (&'a str, &'a str, bool, bool);

#[derive(Default)]
struct Index<'a> {
    messages: BTreeMap<String, &'a DescriptorProto>,
    enums: BTreeMap<String, &'a EnumDescriptorProto>,
    services: BTreeMap<String, BTreeMap<&'a str, Shape<'a>>>,
}

impl<'a> Index<'a> {
    fn new(set: &'a FileDescriptorSet) -> Self {
        let mut index = Index::default();
        for file in &set.file {
            let package = file.package();
            for m in &file.message_type {
                index.message(package, m);
            }
            for e in &file.enum_type {
                index.enums.insert(format!("{package}.{}", e.name()), e);
            }
            for s in &file.service {
                let methods = s
                    .method
                    .iter()
                    .map(|m| {
                        let shape = (
                            m.input_type(),
                            m.output_type(),
                            m.client_streaming(),
                            m.server_streaming(),
                        );
                        (m.name(), shape)
                    })
                    .collect();
                index
                    .services
                    .insert(format!("{package}.{}", s.name()), methods);
            }
        }
        index
    }

    fn message(&mut self, scope: &str, m: &'a DescriptorProto) {
        let name = format!("{scope}.{}", m.name());
        for nested in &m.nested_type {
            self.message(&name, nested);
        }
        for e in &m.enum_type {
            self.enums.insert(format!("{name}.{}", e.name()), e);
        }
        self.messages.insert(name, m);
    }
}

/// Changes in `new` that a peer built against `old` cannot cope with. Removed,
/// retyped and renamed fields, removed values, and changed or removed methods.
pub fn breaking_changes(old: &FileDescriptorSet, new: &FileDescriptorSet) -> Vec<String> {
    let (old, new) = (Index::new(old), Index::new(new));
    let mut found = Vec::new();
    for (name, m) in &old.messages {
        let Some(now) = new.messages.get(name) else {
            found.push(format!("{name}: message removed"));
            continue;
        };
        for f in &m.field {
            let at = format!("{name}: field {} ({})", f.number(), f.name());
            match now.field.iter().find(|n| n.number() == f.number()) {
                None => found.push(format!("{at} removed")),
                Some(n) => {
                    if (n.r#type, n.label, n.type_name()) != (f.r#type, f.label, f.type_name()) {
                        found.push(format!("{at} retyped"));
                    }
                    // JSON encoding uses names.
                    if n.name() != f.name() {
                        found.push(format!("{at} renamed to {}", n.name()));
                    }
                }
            }
        }
    }
    for (name, e) in &old.enums {
        let Some(now) = new.enums.get(name) else {
            found.push(format!("{name}: enum removed"));
            continue;
        };
        for v in &e.value {
            if !now
                .value
                .iter()
                .any(|n| n.number() == v.number() && n.name() == v.name())
            {
                found.push(format!(
                    "{name}: value {} ({}) removed",
                    v.number(),
                    v.name()
                ));
            }
        }
    }
    for (name, methods) in &old.services {
        let Some(now) = new.services.get(name) else {
            found.push(format!("{name}: service removed"));
            continue;
        };
        for (method, shape) in methods {
            match now.get(method) {
                None => found.push(format!("{name}: method {method} removed")),
                Some(n) if n != shape => found.push(format!("{name}: method {method} changed")),
                Some(_) => {}
            }
        }
    }
    found
}
