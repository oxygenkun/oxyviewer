//! Patch only the requested Dublin Core value. Preserve localized alternatives,
//! additional authors, unknown namespaces and the original packet formatting.
use super::MetadataError;
use oxy_media::metadata::xmp::{DC, RDF, XML_LANG};
use roxmltree::{Document, Node};

fn invalid() -> MetadataError {
    MetadataError::Read("Unsupported or ambiguous XMP text property".into())
}

fn replace_content(xml: &str, node: Node<'_, '_>, content: &str) -> Result<String, MetadataError> {
    let raw = &xml[node.range()];
    if let Some(open) = raw.strip_suffix("/>") {
        let name = open[1..].split_whitespace().next().ok_or_else(invalid)?;
        return Ok(format!("{open}>{content}</{name}>"));
    }
    let start = raw.find('>').ok_or_else(invalid)? + 1;
    let end = raw.rfind("</").ok_or_else(invalid)?;
    Ok(format!("{}{content}{}", &raw[..start], &raw[end..]))
}

fn append(xml: &str, node: Node<'_, '_>, content: &str) -> Result<String, MetadataError> {
    let raw = &xml[node.range()];
    if raw.ends_with("/>") {
        return replace_content(xml, node, content);
    }
    let end = raw.rfind("</").ok_or_else(invalid)?;
    Ok(format!("{}{content}{}", &raw[..end], &raw[end..]))
}

pub(super) fn patch(xml: &mut String, name: &str, escaped: &str) -> Result<(), MetadataError> {
    let doc = Document::parse(xml).map_err(|e| MetadataError::Read(e.to_string()))?;
    let mut descriptions = doc.descendants().filter(|n| {
        n.has_tag_name((RDF, "Description"))
            && n.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF")))
    });
    let first = descriptions.clone().next().ok_or_else(invalid)?;
    let creator = name == "creator";
    let container = if creator { "Seq" } else { "Alt" };
    let lang = if creator {
        ""
    } else {
        " xml:lang=\"x-default\""
    };
    let li = format!("<rdf:li xmlns:rdf=\"{RDF}\"{lang}>{escaped}</rdf:li>");
    let mut matches = descriptions.by_ref().filter(|d| {
        d.has_attribute((DC, name)) || d.children().any(|n| n.has_tag_name((DC, name)))
    });
    let description = matches.next().unwrap_or(first);
    if matches.next().is_some() {
        return Err(invalid());
    }
    let mut fields = description
        .children()
        .filter(|n| n.has_tag_name((DC, name)));
    let field = fields.next();
    if fields.next().is_some() {
        return Err(invalid());
    }
    let (range, content) = if let Some(attr) = description.attribute_node((DC, name)) {
        if field.is_some() {
            return Err(invalid());
        }
        (attr.range_value(), escaped.to_owned())
    } else if let Some(field) = field {
        if let Some(list) = field.children().find(Node::is_element) {
            if !list.has_tag_name((RDF, container)) {
                return Err(invalid());
            }
            let item = list.children().find(|n| {
                n.has_tag_name((RDF, "li"))
                    && (creator || n.attribute(XML_LANG) == Some("x-default"))
            });
            if let Some(item) = item {
                if item.children().any(|n| n.is_element()) {
                    return Err(invalid());
                }
                (item.range(), replace_content(xml, item, escaped)?)
            } else {
                (list.range(), append(xml, list, &li)?)
            }
        } else {
            (field.range(), replace_content(xml, field, escaped)?)
        }
    } else {
        let property = format!(
            "<dc:{name} xmlns:dc=\"{DC}\" xmlns:rdf=\"{RDF}\"><rdf:{container}>{li}</rdf:{container}></dc:{name}>"
        );
        (description.range(), append(xml, description, &property)?)
    };
    xml.replace_range(range, &content);
    Document::parse(xml).map_err(|e| MetadataError::Read(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::MetadataPatch;
    use crate::metadata::{patch_sidecar, read_sidecar};
    use std::fs;

    #[test]
    fn text_round_trip_preserves_translations_authors_and_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("x.jpg");
        let xmp = photo.with_extension("xmp");
        fs::write(
            &xmp,
            format!(
                r#"<rdf:RDF xmlns:rdf="{RDF}" xmlns:dc="{DC}">
        <rdf:Description dc:description='old' xmlns:t="urn:test" t:key="untouched">
        <dc:title><rdf:Alt><rdf:li xml:lang="fr">Mer</rdf:li></rdf:Alt></dc:title>
        <dc:creator><rdf:Seq><rdf:li>one</rdf:li><rdf:li>two</rdf:li></rdf:Seq></dc:creator>
        </rdf:Description></rdf:RDF>"#
            ),
        )
        .unwrap();
        patch_sidecar(
            &photo,
            &MetadataPatch {
                title: Some(Some("海 & <sea>".into())),
                description: Some(Some("it's".into())),
                copyright: Some(Some("©".into())),
                creator: Some(Some("作者".into())),
                ..Default::default()
            },
        )
        .unwrap();
        let metadata = read_sidecar(&photo).unwrap();
        assert_eq!(metadata.title.as_deref(), Some("海 & <sea>"));
        assert_eq!(metadata.creator.as_deref(), Some("作者"));
        assert_eq!(metadata.copyright.as_deref(), Some("©"));
        assert_eq!(metadata.description.as_deref(), Some("it's"));
        patch_sidecar(
            &photo,
            &MetadataPatch {
                title: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(read_sidecar(&photo).unwrap().title, None);
        let xml = fs::read_to_string(&xmp).unwrap();
        for part in [">Mer<", ">two<", "untouched"] {
            assert!(xml.contains(part));
        }
        assert!(
            patch_sidecar(
                &photo,
                &MetadataPatch {
                    title: Some(Some("\0".into())),
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(xmp).unwrap(), xml);
    }
}
