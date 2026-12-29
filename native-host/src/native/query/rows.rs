use anyhow::{Context, Result, ensure};
use spacetimedb_execution::{Row, RowBatch};
use spacetimedb_sats::{
    AlgebraicType, AlgebraicValue, ProductType, ProductValue, WithTypespace, bsatn,
    de::DeserializeSeed,
    layout::{AlgebraicTypeLayout, HasLayout},
};
use std::rc::Rc;

// The ABI lends one row at a time. A join can keep rows after the visitor returns.
#[derive(Debug)]
pub(super) struct Batch<'a> {
    data: Vec<u8>,
    ends: Vec<usize>,
    columns: Vec<Column<'a>>,
    checked: Vec<(usize, &'a AlgebraicType)>,
    tail: usize,
    len: usize,
}

#[derive(Debug)]
struct Column<'a> {
    ty: &'a AlgebraicType,
    base: usize,
    offset: usize,
}

impl Column<'_> {
    #[inline]
    fn read(&self, input: &mut &[u8]) -> AlgebraicValue {
        WithTypespace::empty(self.ty)
            .deserialize(bsatn::Deserializer::new(input))
            .expect("validated live field")
    }
}

impl<'a> Batch<'a> {
    pub fn new(ty: &'a ProductType) -> Self {
        let mut columns = Vec::with_capacity(ty.elements.len());
        let mut checked = Vec::new();
        let mut tail = 0;
        // Integers accept every bit pattern. Their BSATN widths need only be counted once.
        for col in &ty.elements {
            let ty = &col.algebraic_type;
            columns.push(Column {
                ty,
                base: checked.len(),
                offset: tail,
            });
            if ty.is_integer() {
                tail += AlgebraicTypeLayout::from(ty.clone()).size();
            } else {
                checked.push((tail, ty));
                tail = 0;
            }
        }
        Self {
            columns,
            checked,
            tail,
            data: Vec::new(),
            ends: vec![0],
            len: 0,
        }
    }

    pub fn reserve(&mut self, count: usize) -> Result<()> {
        let fixed = self.tail + self.checked.iter().map(|(skip, _)| skip).sum::<usize>();
        self.data.try_reserve(count.saturating_mul(fixed))?;
        self.ends
            .try_reserve(count.saturating_mul(self.checked.len()))?;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn push(&mut self, row: &[u8]) -> Result<()> {
        let mut input = row;
        // Exclude the fixed tail of each preceding row. An integer-only scan needs no offset per row.
        let end = self.data.len() + row.len() - self.len * self.tail;
        for &(skip, ty) in &self.checked {
            input = input.get(skip..).context("truncated live row")?;
            WithTypespace::empty(ty).validate(bsatn::Deserializer::new(&mut input))?;
            self.ends.push(end - input.len());
        }
        ensure!(input.len() == self.tail, "wrong live row length");
        self.data.extend_from_slice(row);
        self.len += 1;
        Ok(())
    }

    pub fn into_rows(self) -> Rows<'a> {
        Rows::Packed(0..self.len, Rc::new(self))
    }
}

impl RowBatch for Batch<'_> {
    fn bytes(&self, row: usize) -> &[u8] {
        let start = |i: usize| self.ends[i * self.checked.len()] + i * self.tail;
        &self.data[start(row)..start(row + 1)]
    }

    fn field(&self, row: usize, column: usize) -> AlgebraicValue {
        let col = &self.columns[column];
        let start = self.ends[row * self.checked.len() + col.base] + row * self.tail + col.offset;
        col.read(&mut &self.data[start..])
    }

    fn product(&self, row: usize) -> ProductValue {
        let mut bytes = self.bytes(row);
        self.columns
            .iter()
            .map(|col| col.read(&mut bytes))
            .collect()
    }
}

pub enum Rows<'a> {
    Packed(std::ops::Range<usize>, Rc<dyn RowBatch + 'a>),
    Other(Box<dyn Iterator<Item = Row<'a>> + 'a>),
}

impl<'a> Rows<'a> {
    pub fn other(rows: impl Iterator<Item = Row<'a>> + 'a) -> Self {
        Self::Other(Box::new(rows))
    }
}

impl<'a> Iterator for Rows<'a> {
    type Item = Row<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Packed(range, batch) => range.next().map(|i| Row::Packed(batch.clone(), i)),
            Self::Other(rows) => rows.next(),
        }
    }
}

#[cfg(test)]
#[test]
fn packed_rows_keep_variable_fields_in_their_own_row() -> Result<()> {
    use spacetimedb_sats::{AlgebraicType as Ty, bsatn::ToBsatn, product};
    let ty = ProductType::from([
        ("id", Ty::U64),
        ("name", Ty::String),
        ("active", Ty::Bool),
        ("value", Ty::U32),
    ]);
    let expected = [
        product![1u64, AlgebraicValue::String("first".into()), true, 6u32],
        product![2u64, AlgebraicValue::String("".into()), false, 8u32],
    ];
    let mut batch = Batch::new(&ty);
    for (i, row) in expected.iter().enumerate() {
        batch.push(&bsatn::to_vec(row)?)?;
        for (j, value) in row.elements.iter().enumerate() {
            assert_eq!(&batch.field(i, j), value);
        }
    }
    for (i, row) in batch.into_rows().enumerate() {
        assert_eq!(row.to_product_value(), expected[i]);
        assert_eq!(row.to_bsatn_vec()?, bsatn::to_vec(&expected[i])?);
    }
    let mut bad = bsatn::to_vec(&expected[1])?;
    assert!(Batch::new(&ty).push(&bad[..7]).is_err());
    bad[12] = 2;
    assert!(Batch::new(&ty).push(&bad).is_err());
    bad[12] = 0;
    bad.push(1);
    assert!(Batch::new(&ty).push(&bad).is_err());
    Ok(())
}
