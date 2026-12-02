//! Хранение и расчёт матрицы чаевых одного канала. Проверяется целиком перед записью настроек.
use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Matrix(Vec<Band>);

#[derive(Debug, Serialize)]
struct Band {
    #[serde(with = "rust_decimal::serde::str")]
    from: Decimal,
    #[serde(serialize_with = "upper_bound")]
    to: Option<Decimal>,
    #[serde(with = "rust_decimal::serde::str")]
    pct: Decimal,
}

fn upper_bound<S: serde::Serializer>(to: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
    match to {
        Some(value) => s.collect_str(value),
        None => s.serialize_none(),
    }
}

fn decimal(value: &Value) -> Option<Decimal> {
    let number;
    let text = match value {
        Value::String(s) => s.trim(),
        Value::Number(n) => {
            number = n.to_string();
            &number
        }
        _ => return None,
    };
    Decimal::from_str_exact(text).ok().map(|d| d.normalize())
}

impl Matrix {
    /// Строки сохраняются в порядке интерфейса. Промежутки и пустая матрица допустимы.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let rows = value
            .as_array()
            .ok_or("Матрица чаевых должна быть массивом строк")?;
        let mut bands = Vec::with_capacity(rows.len());
        let mut previous_end = Decimal::ZERO;
        for (i, row) in rows.iter().enumerate() {
            let error = |msg: &str| format!("Чаевые, строка {}: {msg}", i + 1);
            let row = row
                .as_object()
                .ok_or_else(|| error("ожидаются поля from, to и pct"))?;
            if row
                .keys()
                .any(|k| !matches!(k.as_str(), "from" | "to" | "pct"))
            {
                return Err(error("есть неизвестное поле"));
            }
            let number = |key| row.get(key).and_then(decimal);
            let from = number("from")
                .filter(|v| *v >= Decimal::ZERO)
                .ok_or_else(|| error("ОТ должно быть неотрицательным числом USDT"))?;
            let pct = number("pct")
                .filter(|v| (Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(v))
                .ok_or_else(|| error("процент должен быть числом от 0 до 100"))?;
            if from < previous_end {
                return Err(error(
                    "диапазоны пересекаются или расположены не по возрастанию",
                ));
            }
            let to = match row.get("to") {
                Some(Value::Null) if i + 1 == rows.len() => None,
                Some(Value::Null) => {
                    return Err(error("пустое ДО допустимо только в последней строке"));
                }
                _ => Some(
                    number("to")
                        .filter(|v| *v > from)
                        .ok_or_else(|| error("ДО должно быть больше ОТ"))?,
                ),
            };
            if let Some(end) = to {
                previous_end = end;
            }
            bands.push(Band { from, to, pct });
        }
        Ok(Self(bands))
    }

    pub fn tip_usdt(&self, profit: Decimal) -> Decimal {
        let index = self.0.partition_point(|b| b.from <= profit);
        let Some(band) = index.checked_sub(1).and_then(|i| self.0.get(i)) else {
            return Decimal::ZERO;
        };
        if band.to.is_some_and(|end| profit >= end) {
            return Decimal::ZERO;
        }
        // Каждая мантисса Decimal занимает до 96 бит, произведение до 192.
        // Деление на 100 увеличивает масштаб на 2; отбрасываем только непредставимые дробные разряды.
        let mut units = U256::from(profit.mantissa().unsigned_abs())
            * U256::from(band.pct.mantissa().unsigned_abs());
        let mut scale = profit.scale() + band.pct.scale() + 2;
        let max = U256::from(Decimal::MAX.mantissa().unsigned_abs());
        while scale > Decimal::MAX_SCALE || units > max {
            units /= U256::from(10);
            scale -= 1;
        }
        Decimal::from_i128_with_scale(units.to::<u128>() as i128, scale).normalize()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn owner_ladder_uses_half_open_intervals_and_fixed_point_profit() {
        let matrix = Matrix::parse(&json!([
            {"from":"0","to":"10","pct":"1"},
            {"from":"10","to":"30","pct":"2"},
            {"from":"30","to":null,"pct":"3"}
        ]))
        .unwrap();
        for (profit, tip) in [
            ("-4", "0"),
            ("0", "0"),
            ("9", "0.09"),
            ("9.99", "0.0999"),
            ("10", "0.2"),
            ("30", "0.9"),
        ] {
            assert_eq!(
                matrix.tip_usdt(Decimal::from_str_exact(profit).unwrap()),
                Decimal::from_str_exact(tip).unwrap()
            );
        }
        let gaps =
            Matrix::parse(&json!([{"from":1,"to":4,"pct":100},{"from":6,"to":8,"pct":0}])).unwrap();
        for (profit, tip) in [(0, 0), (1, 1), (4, 0), (5, 0), (7, 0), (8, 0)] {
            assert_eq!(gaps.tip_usdt(profit.into()), Decimal::from(tip));
        }
        let full = Matrix::parse(&json!([{"from":0,"to":null,"pct":100}])).unwrap();
        assert_eq!(full.tip_usdt(Decimal::MAX), Decimal::MAX);
        let tiny = Decimal::new(1, 28);
        assert_eq!(full.tip_usdt(tiny), tiny);
        assert_eq!(matrix.tip_usdt(tiny), Decimal::ZERO);
        assert_eq!(
            Matrix::parse(&json!([])).unwrap().tip_usdt(Decimal::TEN),
            Decimal::ZERO
        );
    }

    #[test]
    fn refuses_inexact_overlap_and_invalid_rows_as_one_value() {
        let valid = json!({"from":0,"to":10,"pct":1});
        for bad in [
            json!([valid,{"from":9,"to":20,"pct":1}]),
            json!([{"from":0,"to":null,"pct":1},valid]),
            json!([{"from":"0.00000000000000000000000000001","to":20,"pct":1}]),
            json!([{"from":0,"to":0,"pct":1}]),
            json!([{"from":-1,"to":2,"pct":1}]),
            json!([{"from":0,"to":null,"pct":101}]),
            json!([{"from":0,"to":null,"pct":-1}]),
            json!([{"from":0,"pct":1}]),
            json!([{"from":0,"to":null,"pct":1,"percentage":2}]),
        ] {
            assert!(Matrix::parse(&bad).is_err(), "{bad}");
        }
    }
}
