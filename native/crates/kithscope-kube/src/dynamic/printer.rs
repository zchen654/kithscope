//! Single-resource server printing. Full object and cells come from one Table
//! response; the exact original UID/GVK/scope is checked before either is used.
use super::*;

#[derive(Clone, Debug)]
pub struct PrinterField {
    pub name: String,
    pub value: Value,
    pub value_type: String,
    pub description: String,
    pub priority: u64,
}
pub struct PrinterInspection {
    pub object: Value,
    pub fields: Vec<PrinterField>,
    pub supported: bool,
}
fn bounded_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(2048)
        .collect()
}
fn decode(value: Value, target: &ResourceTarget) -> Result<PrinterInspection, Error> {
    if value["kind"] == "Table" && value["apiVersion"] != "meta.k8s.io/v1" {
        return Err(err(
            ErrorKind::Validation,
            "Server returned an unsupported Table version.",
        ));
    }
    if value["kind"] != "Table" {
        target.check_object(&value)?;
        return Ok(PrinterInspection {
            object: redact_detail(value),
            fields: vec![],
            supported: false,
        });
    }
    let columns = value
        .get("columnDefinitions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "Server table has no column definitions.",
            )
        })?;
    if columns.len() > 64 {
        return Err(err(ErrorKind::Capacity, "Server table exceeds 64 columns."));
    }
    let rows = value
        .get("rows")
        .and_then(Value::as_array)
        .filter(|r| r.len() == 1)
        .ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "Single-resource server table must contain exactly one row.",
            )
        })?;
    let row = &rows[0];
    let object = row.get("object").ok_or_else(|| {
        err(
            ErrorKind::Validation,
            "Server table did not include the original object.",
        )
    })?;
    target.check_object(object)?;
    let cells = row
        .get("cells")
        .and_then(Value::as_array)
        .filter(|c| c.len() == columns.len())
        .ok_or_else(|| {
            err(
                ErrorKind::Validation,
                "Server table cells do not match its columns.",
            )
        })?;
    let fields = columns
        .iter()
        .zip(cells)
        .filter(|(column, _)| column["format"] != "name")
        .map(|(column, cell)| PrinterField {
            name: bounded_text(column, "name"),
            value: cell.clone(),
            value_type: bounded_text(column, "type"),
            description: bounded_text(column, "description"),
            priority: column["priority"].as_u64().unwrap_or(0),
        })
        .collect();
    Ok(PrinterInspection {
        object: redact_detail(object.clone()),
        fields,
        supported: true,
    })
}
impl Connection {
    /// Read-only content negotiation with JSON fallback. Core configuration
    /// payloads must use the explicit value-access APIs instead.
    pub async fn resource_printer_inspection(
        &self,
        target: &ResourceTarget,
    ) -> Result<PrinterInspection, Error> {
        target.validate(self)?;
        if target.resource.group.is_empty() {
            return Err(err(
                ErrorKind::Validation,
                "Core resources use their operational detail projection.",
            ));
        }
        let api = target.resource.api(self, target.namespace.as_deref())?;
        let route = format!(
            "{}/{}?includeObject=Object",
            api.resource_url(),
            encoded_name(&target.name)
        );
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let request = http::Request::get(&route)
            .header(
                http::header::ACCEPT,
                "application/json;as=Table;g=meta.k8s.io;v=v1,application/json",
            )
            .body(Vec::new())
            .map_err(|_| err(ErrorKind::Validation, "Invalid server table route."))?;
        let value = bounded_request(self.client.request(request))
            .await
            .map_err(|e| operation_error(e, "read server printer fields", &route))?;
        decode(value, target)
    }
    /// A custom kind's list columns from its CustomResourceDefinition's printer
    /// columns, read with one GET of `customresourcedefinitions/<plural>.<group>`.
    /// None for kinds with their own columns, built-in and GitOps kinds, and
    /// when the definition is missing, unreadable or declares no usable column.
    pub async fn custom_columns(
        &self,
        resource: &ResourceType,
    ) -> Result<Option<crate::columns::custom::Printer>, Error> {
        if !crate::columns::custom::reads_definition(&resource.group, &resource.kind)
            || !resource
                .plural
                .bytes()
                .chain(resource.group.bytes())
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            return Ok(None);
        }
        let route = format!(
            "/apis/apiextensions.k8s.io/v1/customresourcedefinitions/{}.{}",
            resource.plural, resource.group
        );
        let _permit = self
            .requests
            .acquire()
            .await
            .map_err(|_| err(ErrorKind::Cancelled, "Connection closed."))?;
        let request = http::Request::get(&route)
            .body(Vec::new())
            .map_err(|_| err(ErrorKind::Validation, "Invalid definition route."))?;
        match bounded_request(self.client.request::<Value>(request)).await {
            Ok(definition) => Ok(crate::columns::custom::Printer::from_definition(
                &definition,
                &resource.group,
                &resource.kind,
                &resource.version,
            )),
            Err(e) => {
                let error = operation_error(e, "read the resource definition", &route);
                if matches!(error.kind, ErrorKind::NotFound | ErrorKind::Forbidden) {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn server_table_keeps_false_zero_cells_and_original_object_in_one_get() {
        let object = json!({"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"original","resourceVersion":"r1"},"spec":{"enabled":false}});
        let original = object.clone();
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), "GET");
            assert_eq!(request.uri().query(), Some("includeObject=Object"));
            assert!(
                request.headers()[http::header::ACCEPT]
                    .to_str()
                    .unwrap()
                    .contains("as=Table")
            );
            (200,serde_json::to_vec(&json!({"apiVersion":"meta.k8s.io/v1","kind":"Table","columnDefinitions":[{"name":"Name","format":"name","type":"string"},{"name":"Enabled","type":"boolean"},{"name":"Count","type":"integer"}],"rows":[{"cells":["one",false,0],"object":object}]})).unwrap())
        });
        let target = ResourceTarget {
            stamp: connection.stamp(1),
            resource: ResourceType {
                group: "sample.io".into(),
                version: "v1".into(),
                plural: "widgets".into(),
                kind: "Widget".into(),
                namespaced: true,
                ..Default::default()
            },
            namespace: Some("test".into()),
            name: "one".into(),
            uid: "original".into(),
        };
        let result = connection
            .resource_printer_inspection(&target)
            .await
            .unwrap();
        assert!(result.supported);
        assert_eq!(result.object, original);
        assert_eq!(result.fields.len(), 2);
        assert_eq!(result.fields[0].value, false);
        assert_eq!(result.fields[1].value, 0);
        let mut replaced = target.clone();
        replaced.uid = "new".into();
        assert_eq!(
            connection
                .resource_printer_inspection(&replaced)
                .await
                .err()
                .unwrap()
                .kind,
            ErrorKind::Replaced
        );
        let plain = decode(original.clone(), &target).unwrap();
        assert!(!plain.supported);
        assert_eq!(plain.object, original);
        assert!(decode(json!({"apiVersion":"meta.k8s.io/v1","kind":"Table","columnDefinitions":[],"rows":[{"cells":[],"object":{"apiVersion":"sample.io/v1","kind":"Widget","metadata":{"name":"one","namespace":"test","uid":"wrong"}}}]}),&target).is_err());
    }
    #[tokio::test]
    async fn custom_columns_read_the_definition_once_and_treat_absent_or_denied_as_none() {
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = requests.clone();
        let connection = crate::tests::fake(move |request| {
            assert_eq!(request.method(), "GET");
            let path = request.uri().path().to_owned();
            seen.lock().unwrap().push(path.clone());
            match path.as_str() {
                "/apis/apiextensions.k8s.io/v1/customresourcedefinitions/widgets.sample.io" => (200, serde_json::to_vec(&json!({"apiVersion":"apiextensions.k8s.io/v1","kind":"CustomResourceDefinition","spec":{"group":"sample.io","names":{"kind":"Widget","plural":"widgets"},"versions":[{"name":"v1","additionalPrinterColumns":[{"name":"Replicas","type":"integer","jsonPath":".spec.replicas"}]}]}})).unwrap()),
                "/apis/apiextensions.k8s.io/v1/customresourcedefinitions/denied.sample.io" => (403, serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403})).unwrap()),
                _ => (404, serde_json::to_vec(&json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404})).unwrap()),
            }
        });
        let custom = |plural: &str, group: &str, kind: &str| ResourceType {
            group: group.into(),
            version: "v1".into(),
            plural: plural.into(),
            kind: kind.into(),
            namespaced: true,
            ..Default::default()
        };
        let printer = connection
            .custom_columns(&custom("widgets", "sample.io", "Widget"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(printer.columns[0].key, "integer:.spec.replicas");
        assert!(
            connection
                .custom_columns(&custom("denied", "sample.io", "Denied"))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            connection
                .custom_columns(&custom("gadgets", "sample.io", "Gadget"))
                .await
                .unwrap()
                .is_none()
        );
        // Built-in, GitOps and registered kinds are never looked up.
        for (plural, group, kind) in [
            ("statefulsets", "apps", "StatefulSet"),
            ("ingresses", "networking.k8s.io", "Ingress"),
            ("applications", "argoproj.io", "Application"),
            (
                "kustomizations",
                "kustomize.toolkit.fluxcd.io",
                "Kustomization",
            ),
            (
                "customresourcedefinitions",
                "apiextensions.k8s.io",
                "CustomResourceDefinition",
            ),
            ("bad/route", "sample.io", "Widget"),
        ] {
            assert!(
                connection
                    .custom_columns(&custom(plural, group, kind))
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(requests.lock().unwrap().len(), 3);
    }
}
