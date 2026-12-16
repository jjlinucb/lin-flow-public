//! A PostgREST stand-in for the dictionary sync's tests: upserts on the conflict columns, pages
//! with offset and limit.

use crate::net::{HttpRequest, HttpResponse, NetError, Transport};
use serde_json::Value;
use std::sync::Mutex;

#[derive(Default)]
pub struct FakeTable {
    pub rows: Mutex<Vec<Value>>,
    pub requests: Mutex<Vec<HttpRequest>>,
    pub fail_with: Mutex<Option<u16>>,
    pub conflict: Vec<&'static str>,
    pub max_rows: usize,
}

impl Transport for FakeTable {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, NetError> {
        self.requests.lock().unwrap().push(request.clone());
        if let Some(code) = *self.fail_with.lock().unwrap() {
            return Ok(HttpResponse { status: code, body: b"{\"message\":\"nope\"}".to_vec() });
        }
        let mut rows = self.rows.lock().unwrap();
        if request.method == "POST" {
            let incoming: Vec<Value> = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            for row in &incoming {
                let same = |r: &Value| self.conflict.iter().all(|k| r[*k] == row[*k]);
                match rows.iter_mut().find(|r| same(r)) {
                    Some(r) => *r = row.clone(),
                    None => rows.push(row.clone()),
                }
            }
            let back = if request.header_value("Prefer").unwrap_or("").contains("representation") { serde_json::to_vec(&incoming).unwrap() } else { vec![] };
            return Ok(HttpResponse { status: 201, body: back });
        }
        let q = |name: &str| request.url.split(['?', '&']).find_map(|p| p.strip_prefix(&format!("{name}="))).and_then(|v| v.parse::<usize>().ok());
        let (offset, limit) = (q("offset").unwrap_or(0), q("limit").unwrap_or(usize::MAX).min(self.max_rows.max(1)));
        let page: Vec<Value> = rows.iter().skip(offset).take(limit).cloned().collect();
        Ok(HttpResponse { status: 200, body: serde_json::to_vec(&page).unwrap() })
    }
}
