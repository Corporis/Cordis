//! A table of Cloudflare's answers, for tests: answers by method and path,
//! and records what was asked.

use std::sync::Mutex;

use serde_json::{Value, json};

use super::api::{BASE, Transport};

/// Answers by method and path; records what was asked.
#[derive(Default)]
pub(crate) struct Table {
    answers: Vec<(String, String, Value)>,
    asked: Mutex<Vec<(String, String, Option<Value>)>>,
}

impl Table {
    pub(crate) fn answer(mut self, method: &str, path: &str, result: Value) -> Self {
        self.answers.push((
            method.into(),
            path.into(),
            json!({"success": true, "errors": [], "result": result}),
        ));
        self
    }
    pub(crate) fn refuse(mut self, method: &str, path: &str, message: &str) -> Self {
        self.answers.push((
            method.into(),
            path.into(),
            json!({"success": false, "errors": [{"code": 1, "message": message}]}),
        ));
        self
    }
    pub(crate) fn asked(&self) -> Vec<(String, String)> {
        self.asked.lock().unwrap().iter().map(|(m, p, _)| (m.clone(), p.clone())).collect()
    }
    pub(crate) fn body(&self, method: &str, path: &str) -> Option<Value> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .find(|(m, p, _)| m == method && p == path)
            .and_then(|(_, _, b)| b.clone())
    }
}

impl Transport for Table {
    fn send(
        &self,
        method: &str,
        url: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        assert_eq!(token, "secret-token");
        let path = url.strip_prefix(BASE).unwrap().to_owned();
        self.asked.lock().unwrap().push((method.into(), path.clone(), body.cloned()));
        let answer = self.answers.iter().find(|(m, p, _)| m == method && *p == path);
        match answer {
            Some((_, _, body)) if body["success"] == true => Ok((200, body.clone())),
            Some((_, _, body)) => Ok((400, body.clone())),
            None => Ok((200, json!({"success": true, "result": []}))),
        }
    }
}
