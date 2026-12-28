// SPDX-License-Identifier: MPL-2.0

//! Reading a manifest. [`Manifest::parse`] checks every rule of the format
//! once. After that the views borrow from the bytes and can't fail.

use std::collections::HashSet;

use crate::{
    ATTRIBUTE_LEN, ELEMENT_LEN, Error, FORMAT_VERSION, HEADER_LEN, MAGIC, MAX_ATTRIBUTES,
    MAX_DEPTH, MAX_LENGTH, NAMESPACE_LEN, NONE, XML_NAMESPACE, XMLNS_NAMESPACE, fnv1a64, is_name,
    is_prefix, is_xml_text,
};

#[derive(Clone, Copy)]
struct NamespaceRecord<'a> {
    uri: &'a str,
    prefix: &'a str,
}

#[derive(Clone, Copy)]
struct ElementRecord<'a> {
    namespace: Option<u32>,
    local: &'a str,
    text: Option<&'a str>,
    first_attribute: usize,
    attribute_count: usize,
    descendants: usize,
    /// The next sibling's index, or `NONE`.
    next_sibling: u32,
}

#[derive(Clone, Copy)]
struct AttributeRecord<'a> {
    namespace: Option<u32>,
    local: &'a str,
    value: &'a str,
}

/// A parsed manifest, borrowing its strings from the bytes.
pub struct Manifest<'a> {
    namespaces: Vec<NamespaceRecord<'a>>,
    elements: Vec<ElementRecord<'a>>,
    attributes: Vec<AttributeRecord<'a>>,
}

/// Reads a little-endian `u32`. Panics if it isn't inside `bytes`, so
/// callers check the bounds first.
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// Reserves `len` bytes at `*offset` within `total`, returning where they
/// start.
fn take(offset: &mut usize, len: Option<usize>, total: usize) -> Result<usize, Error> {
    let len = len.ok_or(Error::TooLarge)?;
    let start = *offset;
    let end = start.checked_add(len).ok_or(Error::TooLarge)?;
    if end > total {
        return Err(Error::Truncated);
    }
    *offset = end;
    Ok(start)
}

fn optional(index: u32) -> Option<u32> {
    (index != NONE).then_some(index)
}

impl<'a> Manifest<'a> {
    /// Parses and checks a manifest. Bytes after its total length are
    /// ignored, so the padding of an ELF note is fine.
    pub fn parse(bytes: &'a [u8]) -> Result<Manifest<'a>, Error> {
        if bytes.len() < 8 || bytes[..8] != MAGIC {
            return Err(Error::BadMagic);
        }
        if bytes.len() < HEADER_LEN {
            return Err(Error::Truncated);
        }
        let version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if version != FORMAT_VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let flags = u16::from_le_bytes([bytes[10], bytes[11]]);
        if flags != 0 {
            return Err(Error::UnsupportedFlags(flags));
        }
        let total = u32_at(bytes, 12) as usize;
        if total > MAX_LENGTH {
            return Err(Error::TooLarge);
        }
        if total < HEADER_LEN || !total.is_multiple_of(4) {
            return Err(Error::BadLength);
        }
        if total > bytes.len() {
            return Err(Error::Truncated);
        }
        let bytes = &bytes[..total];
        let checksum = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
        if fnv1a64(&bytes[24..]) != checksum {
            return Err(Error::BadChecksum);
        }

        let string_count = u32_at(bytes, 24) as usize;
        let namespace_count = u32_at(bytes, 28) as usize;
        let element_count = u32_at(bytes, 32) as usize;
        let attribute_count = u32_at(bytes, 36) as usize;
        let data_len = u32_at(bytes, 40) as usize;

        let mut offset = HEADER_LEN;
        let offsets_at = take(
            &mut offset,
            string_count.checked_add(1).and_then(|n| n.checked_mul(4)),
            total,
        )?;
        let namespaces_at = take(
            &mut offset,
            namespace_count.checked_mul(NAMESPACE_LEN),
            total,
        )?;
        let elements_at = take(&mut offset, element_count.checked_mul(ELEMENT_LEN), total)?;
        let attributes_at = take(
            &mut offset,
            attribute_count.checked_mul(ATTRIBUTE_LEN),
            total,
        )?;
        let data_at = take(&mut offset, Some(data_len), total)?;
        let padded = offset.next_multiple_of(4);
        if padded != total || bytes[offset..padded].iter().any(|&b| b != 0) {
            return Err(Error::BadLength);
        }

        // Strings have to be contiguous, in order, and valid UTF-8 holding
        // only characters XML allows.
        let data = &bytes[data_at..data_at + data_len];
        let mut strings: Vec<&'a str> = Vec::with_capacity(string_count);
        let mut previous = u32_at(bytes, offsets_at) as usize;
        if previous != 0 {
            return Err(Error::BadString);
        }
        for i in 1..=string_count {
            let next = u32_at(bytes, offsets_at + 4 * i) as usize;
            if next < previous || next > data_len {
                return Err(Error::BadString);
            }
            let s = std::str::from_utf8(&data[previous..next]).map_err(|_| Error::BadString)?;
            if !is_xml_text(s) {
                return Err(Error::BadString);
            }
            strings.push(s);
            previous = next;
        }
        if previous != data_len {
            return Err(Error::BadString);
        }
        let string = |index: u32| strings.get(index as usize).copied().ok_or(Error::BadIndex);
        let namespace_index = |index: u32| match optional(index) {
            Some(i) if i as usize >= namespace_count => Err(Error::BadIndex),
            other => Ok(other),
        };

        // Namespaces need unique, non-empty, unreserved URIs and unique
        // prefixes.
        let mut namespaces = Vec::with_capacity(namespace_count);
        let mut uris = HashSet::new();
        let mut prefixes = HashSet::new();
        for i in 0..namespace_count {
            let at = namespaces_at + i * NAMESPACE_LEN;
            let uri = string(u32_at(bytes, at))?;
            let prefix = string(u32_at(bytes, at + 4))?;
            if uri.is_empty() || uri == XML_NAMESPACE || uri == XMLNS_NAMESPACE || !uris.insert(uri)
            {
                return Err(Error::BadNamespace(uri.to_owned()));
            }
            if !is_prefix(prefix) {
                return Err(Error::BadName(prefix.to_owned()));
            }
            if !prefixes.insert(prefix) {
                return Err(Error::BadNamespace(format!(
                    "{uri} (prefix {prefix:?} repeated)"
                )));
            }
            namespaces.push(NamespaceRecord { uri, prefix });
        }

        let mut attributes = Vec::with_capacity(attribute_count);
        for i in 0..attribute_count {
            let at = attributes_at + i * ATTRIBUTE_LEN;
            let namespace = namespace_index(u32_at(bytes, at))?;
            let local = string(u32_at(bytes, at + 4))?;
            let value = string(u32_at(bytes, at + 8))?;
            if !is_name(local) || (namespace.is_none() && local == "xmlns") {
                return Err(Error::BadName(local.to_owned()));
            }
            attributes.push(AttributeRecord {
                namespace,
                local,
                value,
            });
        }

        // Elements have to form one tree in preorder, with each subtree
        // inside its parent's, and attributes stored in element order.
        if element_count == 0 {
            return Err(Error::NoRoot);
        }
        let mut elements = Vec::with_capacity(element_count);
        // The exclusive ends of the open ancestors' subtrees.
        let mut open: Vec<usize> = Vec::new();
        let mut next_attribute = 0usize;
        let mut seen: Vec<(Option<u32>, &str)> = Vec::new();
        for i in 0..element_count {
            let at = elements_at + i * ELEMENT_LEN;
            let namespace = namespace_index(u32_at(bytes, at))?;
            let local = string(u32_at(bytes, at + 4))?;
            let text = optional(u32_at(bytes, at + 8)).map(string).transpose()?;
            let first_attribute = u32_at(bytes, at + 12) as usize;
            let count = u32_at(bytes, at + 16) as usize;
            let descendants = u32_at(bytes, at + 20) as usize;

            if !is_name(local) {
                return Err(Error::BadName(local.to_owned()));
            }
            let end = i
                .checked_add(1)
                .and_then(|n| n.checked_add(descendants))
                .ok_or(Error::BadStructure)?;
            while open.last().is_some_and(|&e| e <= i) {
                open.pop();
            }
            let next_sibling = match open.last() {
                None if i != 0 || end != element_count => return Err(Error::BadStructure),
                Some(&parent_end) if end > parent_end => return Err(Error::BadStructure),
                Some(&parent_end) if end < parent_end => end as u32,
                _ => NONE,
            };
            open.push(end);
            if open.len() > MAX_DEPTH {
                return Err(Error::TooDeep);
            }
            if descendants > 0 && text.is_some() {
                return Err(Error::MixedContent);
            }

            if count > MAX_ATTRIBUTES {
                return Err(Error::TooManyAttributes);
            }
            if first_attribute != next_attribute {
                return Err(Error::BadStructure);
            }
            next_attribute = first_attribute
                .checked_add(count)
                .filter(|&n| n <= attribute_count)
                .ok_or(Error::BadIndex)?;
            seen.clear();
            seen.extend(
                attributes[first_attribute..next_attribute]
                    .iter()
                    .map(|a| (a.namespace, a.local)),
            );
            seen.sort_unstable();
            if let Some(w) = seen.windows(2).find(|w| w[0] == w[1]) {
                return Err(Error::DuplicateAttribute(w[0].1.to_owned()));
            }

            elements.push(ElementRecord {
                namespace,
                local,
                text,
                first_attribute,
                attribute_count: count,
                descendants,
                next_sibling,
            });
        }
        if next_attribute != attribute_count {
            return Err(Error::BadStructure);
        }

        Ok(Manifest {
            namespaces,
            elements,
            attributes,
        })
    }

    /// The root element.
    pub fn root(&self) -> ElementView<'_, 'a> {
        ElementView {
            manifest: self,
            index: 0,
        }
    }

    /// The namespaces the document uses, as (URI, prefix) pairs.
    pub fn namespaces(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.namespaces.iter().map(|n| (n.uri, n.prefix))
    }

    /// The number of elements (element 0 is the root).
    pub fn element_count(&self) -> usize {
        self.elements.len()
    }

    /// Element `index`, in document order.
    pub fn element(&self, index: usize) -> Option<ElementView<'_, 'a>> {
        (index < self.elements.len()).then_some(ElementView {
            manifest: self,
            index,
        })
    }

    fn uri(&self, namespace: Option<u32>) -> Option<&'a str> {
        namespace.map(|i| self.namespaces[i as usize].uri)
    }
}

/// An element of a parsed manifest.
#[derive(Clone, Copy)]
pub struct ElementView<'m, 'a: 'm> {
    manifest: &'m Manifest<'a>,
    index: usize,
}

/// An attribute of a parsed manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttributeView<'a> {
    pub namespace: Option<&'a str>,
    pub local_name: &'a str,
    pub value: &'a str,
}

impl<'m, 'a: 'm> ElementView<'m, 'a> {
    fn record(&self) -> &'m ElementRecord<'a> {
        &self.manifest.elements[self.index]
    }

    /// The element's index in document order (the root is 0).
    pub fn index(&self) -> usize {
        self.index
    }

    /// The number of attributes.
    pub fn attribute_count(&self) -> usize {
        self.record().attribute_count
    }

    /// Attribute `i`, in document order.
    pub fn attribute_at(&self, i: usize) -> Option<AttributeView<'a>> {
        self.attributes().nth(i)
    }

    /// The number of elements below it in its subtree.
    pub fn descendant_count(&self) -> usize {
        self.record().descendants
    }

    /// The first child's index, if there is one.
    pub fn first_child(&self) -> Option<usize> {
        (self.record().descendants > 0).then_some(self.index + 1)
    }

    /// The next sibling's index, if there is one.
    pub fn next_sibling(&self) -> Option<usize> {
        optional(self.record().next_sibling).map(|i| i as usize)
    }

    /// The element's namespace URI, if it has one.
    pub fn namespace(&self) -> Option<&'a str> {
        self.manifest.uri(self.record().namespace)
    }

    /// The element's local name.
    pub fn local_name(&self) -> &'a str {
        self.record().local
    }

    /// Whether the element is called `local` in `namespace`.
    pub fn is(&self, namespace: Option<&str>, local: &str) -> bool {
        self.namespace() == namespace && self.local_name() == local
    }

    /// The element's text, if it has any.
    pub fn text(&self) -> Option<&'a str> {
        self.record().text
    }

    /// The element's attributes, in document order.
    pub fn attributes(&self) -> impl Iterator<Item = AttributeView<'a>> + 'm {
        let record = self.record();
        let manifest = self.manifest;
        manifest.attributes[record.first_attribute..record.first_attribute + record.attribute_count]
            .iter()
            .map(move |a| AttributeView {
                namespace: manifest.uri(a.namespace),
                local_name: a.local,
                value: a.value,
            })
    }

    /// The value of the attribute called `local` in `namespace`.
    pub fn attribute(&self, namespace: Option<&str>, local: &str) -> Option<&'a str> {
        self.attributes()
            .find(|a| a.namespace == namespace && a.local_name == local)
            .map(|a| a.value)
    }

    /// The element's children, in document order.
    pub fn children(&self) -> Children<'m, 'a> {
        Children {
            manifest: self.manifest,
            next: self.index + 1,
            end: self.index + 1 + self.record().descendants,
        }
    }

    /// Its children called `local` in `namespace`, in document order.
    pub fn children_named<'n>(
        &self,
        namespace: Option<&'n str>,
        local: &'n str,
    ) -> impl Iterator<Item = ElementView<'m, 'a>> + use<'n, 'm, 'a> {
        self.children().filter(move |c| c.is(namespace, local))
    }

    /// Its first child called `local` in `namespace`.
    pub fn child(&self, namespace: Option<&str>, local: &str) -> Option<ElementView<'m, 'a>> {
        self.children().find(|c| c.is(namespace, local))
    }
}

/// The children of an element.
pub struct Children<'m, 'a: 'm> {
    manifest: &'m Manifest<'a>,
    next: usize,
    end: usize,
}

impl<'m, 'a: 'm> Iterator for Children<'m, 'a> {
    type Item = ElementView<'m, 'a>;

    fn next(&mut self) -> Option<ElementView<'m, 'a>> {
        if self.next >= self.end {
            return None;
        }
        let view = ElementView {
            manifest: self.manifest,
            index: self.next,
        };
        self.next += 1 + self.manifest.elements[self.next].descendants;
        Some(view)
    }
}
