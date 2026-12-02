//! Tantivy full-text index of extracted content. Lives in `<data-dir>/content-index/`.

use std::path::Path;
use tantivy::collector::{Count, TopDocs};
use tantivy::query::QueryParser;
use tantivy::schema::{
    FAST, Field, INDEXED, IndexRecordOption, STORED, Schema, TextFieldIndexing, TextOptions, Value,
};
use tantivy::snippet::SnippetGenerator;
use tantivy::tokenizer::{
    AsciiFoldingFilter, LowerCaser, RemoveLongFilter, SimpleTokenizer, TextAnalyzer,
};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};

const TOKENIZER: &str = "oe_text";
const WRITER_HEAP: usize = 64 << 20;

pub use tantivy::TantivyError as IndexError;

pub struct ContentIndex {
    index: Index,
    reader: IndexReader,
    f_id: Field,
    f_body: Field,
}

/// One content-search hit: file id + highlighted snippet (HTML-escaped, `<mark>` only).
#[derive(Debug, Clone)]
pub struct Hit {
    pub file_id: i64,
    pub score: f32,
}

fn schema() -> (Schema, Field, Field) {
    let mut b = Schema::builder();
    let f_id = b.add_u64_field("file_id", INDEXED | FAST | STORED);
    let body = TextOptions::default()
        .set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(TOKENIZER)
                .set_index_option(IndexRecordOption::WithFreqsAndPositions),
        )
        .set_stored();
    let f_body = b.add_text_field("body", body);
    (b.build(), f_id, f_body)
}

impl ContentIndex {
    /// Open or create the index in `dir`, which must already exist (inside the app-data dir).
    pub fn open(dir: &Path) -> Result<ContentIndex, IndexError> {
        let (schema, ..) = schema();
        let d = tantivy::directory::MmapDirectory::open(dir)?;
        Self::init(Index::open_or_create(d, schema)?)
    }

    pub fn open_in_ram() -> Result<ContentIndex, IndexError> {
        Self::init(Index::create_in_ram(schema().0))
    }

    fn init(index: Index) -> Result<ContentIndex, IndexError> {
        index.tokenizers().register(
            TOKENIZER,
            TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(RemoveLongFilter::limit(40))
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .build(),
        );
        let s = index.schema();
        let f_id = s.get_field("file_id")?;
        let f_body = s.get_field("body")?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()?;
        Ok(ContentIndex {
            index,
            reader,
            f_id,
            f_body,
        })
    }

    pub fn writer(&self) -> Result<ContentWriter, IndexError> {
        Ok(ContentWriter {
            w: self.index.writer(WRITER_HEAP)?,
            f_id: self.f_id,
            f_body: self.f_body,
        })
    }

    pub fn reload(&self) -> Result<(), IndexError> {
        self.reader.reload()
    }

    pub fn num_docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    /// Ranked file ids matching `query` (all terms must match; lenient syntax).
    pub fn search(&self, query: &str, limit: usize) -> Result<(usize, Vec<Hit>), IndexError> {
        let searcher = self.reader.searcher();
        let q = self.parse(query);
        let (count, top) = searcher.search(
            &q,
            &(Count, TopDocs::with_limit(limit.max(1)).order_by_score()),
        )?;
        let mut hits = Vec::with_capacity(top.len());
        for (score, addr) in top {
            let d: TantivyDocument = searcher.doc(addr)?;
            if let Some(id) = d.get_first(self.f_id).and_then(|v| v.as_u64()) {
                hits.push(Hit {
                    file_id: id as i64,
                    score,
                });
            }
        }
        Ok((count, hits))
    }

    /// HTML snippets (escaped, highlights in `<mark>`) for the given file ids.
    pub fn snippets(&self, query: &str, ids: &[i64]) -> Result<Vec<(i64, String)>, IndexError> {
        let searcher = self.reader.searcher();
        let q = self.parse(query);
        let mut snip = SnippetGenerator::create(&searcher, &*q, self.f_body)?;
        snip.set_max_num_chars(240);
        let mut out = vec![];
        for &id in ids {
            let term = Term::from_field_u64(self.f_id, id as u64);
            let tq = tantivy::query::TermQuery::new(term, IndexRecordOption::Basic);
            let top = searcher.search(&tq, &TopDocs::with_limit(1).order_by_score())?;
            if let Some((_, addr)) = top.first() {
                let d: TantivyDocument = searcher.doc(*addr)?;
                let mut s = snip.snippet_from_doc(&d);
                s.set_snippet_prefix_postfix("<mark>", "</mark>");
                out.push((id, s.to_html()));
            }
        }
        Ok(out)
    }

    /// The stored (extracted) text of a file, if indexed.
    pub fn stored_text(&self, file_id: i64) -> Result<Option<String>, IndexError> {
        let searcher = self.reader.searcher();
        let term = Term::from_field_u64(self.f_id, file_id as u64);
        let tq = tantivy::query::TermQuery::new(term, IndexRecordOption::Basic);
        let top = searcher.search(&tq, &TopDocs::with_limit(1).order_by_score())?;
        let Some((_, addr)) = top.first() else {
            return Ok(None);
        };
        let d: TantivyDocument = searcher.doc(*addr)?;
        Ok(d.get_first(self.f_body)
            .and_then(|v| v.as_str())
            .map(str::to_string))
    }

    fn parse(&self, query: &str) -> Box<dyn tantivy::query::Query> {
        let mut p = QueryParser::for_index(&self.index, vec![self.f_body]);
        p.set_conjunction_by_default();
        p.parse_query_lenient(query).0
    }
}

pub struct ContentWriter {
    w: IndexWriter,
    f_id: Field,
    f_body: Field,
}

impl ContentWriter {
    /// Replace the document for `file_id`.
    pub fn upsert(&mut self, file_id: i64, body: &str) -> Result<(), IndexError> {
        self.delete(file_id);
        self.w
            .add_document(doc!(self.f_id => file_id as u64, self.f_body => body))?;
        Ok(())
    }

    pub fn delete(&mut self, file_id: i64) {
        self.w
            .delete_term(Term::from_field_u64(self.f_id, file_id as u64));
    }

    pub fn commit(&mut self) -> Result<(), IndexError> {
        self.w.commit()?;
        Ok(())
    }
}
