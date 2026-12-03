//! Zero-copy Arrow C Data Interface (PyCapsule protocol) for `ftern-py` (spec 14 §6).
//!
//! Export (`ArrowStream`) is 100% safe Rust: Polars (`pl.from_arrow`), PyArrow (`pa.table`),
//! and DuckDB consume `__arrow_c_stream__` / `__arrow_c_schema__` directly with zero copy.
//! Import (`read_arrow_input`) consumes `__arrow_c_stream__` or `__arrow_c_array__` capsules
//! from Polars, PyArrow, DuckDB, or `ArrowStream`.

use ftern::arrow::array::{RecordBatchReader, StructArray};
use ftern::arrow::datatypes::SchemaRef;
use ftern::arrow::ffi::{FFI_ArrowArray, FFI_ArrowSchema};
use ftern::arrow::ffi_stream::{FFI_ArrowArrayStream, RecordBatchStreamReader};
use ftern::arrow::record_batch::{RecordBatch, RecordBatchIterator};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyCapsule;

/// An Arrow record-batch stream implementing the Arrow PyCapsule Interface
/// (`__arrow_c_schema__` and `__arrow_c_stream__`). Consumed zero-copy by Polars, PyArrow
/// and DuckDB.
#[pyclass(unsendable, module = "ftern._ftern")]
pub struct ArrowStream {
    schema: SchemaRef,
    batch: Option<RecordBatch>,
    num_rows: usize,
}

impl ArrowStream {
    pub fn from_batch(batch: RecordBatch) -> Self {
        let schema = batch.schema();
        let num_rows = batch.num_rows();
        Self {
            schema,
            batch: Some(batch),
            num_rows,
        }
    }
}

#[pymethods]
impl ArrowStream {
    #[getter]
    fn num_rows(&self) -> usize {
        self.num_rows
    }

    #[getter]
    fn num_columns(&self) -> usize {
        self.schema.fields().len()
    }

    #[getter]
    fn column_names(&self) -> Vec<String> {
        self.schema.fields().iter().map(|f| f.name().clone()).collect()
    }

    /// Arrow PyCapsule schema export (`"arrow_schema"`).
    fn __arrow_c_schema__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyCapsule>> {
        let ffi_schema = FFI_ArrowSchema::try_from(self.schema.as_ref()).map_err(|e| PyValueError::new_err(format!("arrow schema export: {e}")))?;
        PyCapsule::new_with_value(py, ffi_schema, c"arrow_schema")
    }

    /// Arrow PyCapsule stream export (`"arrow_array_stream"`). Consumes the buffered batch
    /// zero-copy; a second call yields an empty stream with the same schema.
    #[pyo3(signature = (requested_schema = None))]
    fn __arrow_c_stream__<'py>(&mut self, py: Python<'py>, requested_schema: Option<&Bound<'py, PyAny>>) -> PyResult<Bound<'py, PyCapsule>> {
        let _ = requested_schema;
        let batches: Vec<std::result::Result<RecordBatch, ftern::arrow::error::ArrowError>> = self.batch.take().into_iter().map(Ok).collect();
        let iter = RecordBatchIterator::new(batches, self.schema.clone());
        let ffi_stream = FFI_ArrowArrayStream::new(Box::new(iter));
        PyCapsule::new_with_value(py, ffi_stream, c"arrow_array_stream")
    }

    fn __repr__(&self) -> String {
        format!("ArrowStream(rows={}, columns={:?})", self.num_rows, self.column_names())
    }
}

/// Read Arrow record batches from any Python object implementing the Arrow PyCapsule
/// Interface (`__arrow_c_stream__` or `__arrow_c_array__`): Polars DataFrames, PyArrow
/// Tables/RecordBatches/RecordBatchReaders, DuckDB relations, or `ArrowStream`.
pub fn read_arrow_input(obj: &Bound<'_, PyAny>) -> PyResult<(SchemaRef, Vec<RecordBatch>)> {
    if obj.hasattr("__arrow_c_stream__")? {
        let cap_any = obj.call_method0("__arrow_c_stream__")?;
        let cap = cap_any
            .cast::<PyCapsule>()
            .map_err(|_| PyTypeError::new_err("__arrow_c_stream__ did not return a PyCapsule"))?;
        let ptr = cap
            .pointer_checked(Some(c"arrow_array_stream"))
            .map_err(|e| PyTypeError::new_err(format!("invalid arrow_array_stream capsule: {e}")))?;
        // SAFETY: `pointer_checked` verified the capsule name `"arrow_array_stream"` and a
        // non-null pointer to an `FFI_ArrowArrayStream`. `from_raw` moves ownership of the
        // C stream (replacing its release callback with NULL), so the capsule's destructor
        // becomes a no-op.
        let reader = unsafe { RecordBatchStreamReader::from_raw(ptr.as_ptr().cast::<FFI_ArrowArrayStream>()) }
            .map_err(|e| PyValueError::new_err(format!("arrow stream import: {e}")))?;
        let schema = reader.schema();
        let mut batches = Vec::new();
        for b in reader {
            batches.push(b.map_err(|e| PyValueError::new_err(format!("arrow stream read: {e}")))?);
        }
        return Ok((schema, batches));
    }

    if obj.hasattr("__arrow_c_array__")? {
        let pair = obj.call_method0("__arrow_c_array__")?;
        let (schema_any, array_any): (Bound<'_, PyAny>, Bound<'_, PyAny>) = pair.extract()?;
        let schema_cap = schema_any
            .cast::<PyCapsule>()
            .map_err(|_| PyTypeError::new_err("__arrow_c_array__[0] is not a PyCapsule"))?;
        let array_cap = array_any
            .cast::<PyCapsule>()
            .map_err(|_| PyTypeError::new_err("__arrow_c_array__[1] is not a PyCapsule"))?;
        let s_ptr = schema_cap
            .pointer_checked(Some(c"arrow_schema"))
            .map_err(|e| PyTypeError::new_err(format!("invalid arrow_schema capsule: {e}")))?;
        let a_ptr = array_cap
            .pointer_checked(Some(c"arrow_array"))
            .map_err(|e| PyTypeError::new_err(format!("invalid arrow_array capsule: {e}")))?;
        // SAFETY: `pointer_checked` verified both capsule names and non-null pointers.
        // We swap the `FFI_ArrowArray` out with an empty one so ownership transfers to
        // `from_ffi` and the capsule destructor is a no-op; `FFI_ArrowSchema` is borrowed.
        let data = unsafe {
            let ffi_schema = &*s_ptr.as_ptr().cast::<FFI_ArrowSchema>();
            let ffi_array = std::ptr::replace(a_ptr.as_ptr().cast::<FFI_ArrowArray>(), FFI_ArrowArray::empty());
            ftern::arrow::ffi::from_ffi(ffi_array, ffi_schema)
        }
        .map_err(|e| PyValueError::new_err(format!("arrow array import: {e}")))?;
        let sa = StructArray::from(data);
        let batch = RecordBatch::from(&sa);
        let schema = batch.schema();
        return Ok((schema, vec![batch]));
    }

    Err(PyTypeError::new_err(
        "expected an Arrow-compatible table (implementing __arrow_c_stream__ or __arrow_c_array__, such as a Polars DataFrame or PyArrow Table)",
    ))
}
