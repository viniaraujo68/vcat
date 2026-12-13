import datetime
from pathlib import Path

import openpyxl
import pyarrow
import pyarrow.parquet

FIXTURES = Path(__file__).parent


def make_workbook() -> None:
    workbook = openpyxl.Workbook()
    orders = workbook.active
    orders.title = "orders"
    orders.append(["id", "customer", "amount", "due", "paid"])
    orders.append([1, "Ana", 1500.5, datetime.date(2026, 12, 10), True])
    orders.append([2, "João", 20, datetime.datetime(2026, 12, 11, 8, 30), False])
    orders.append([3, None, 7.25, None, None])
    notes = workbook.create_sheet("notes")
    notes.append(["code", "text"])
    notes.append(["007", "kept as text"])
    workbook.create_sheet("empty")
    workbook.save(FIXTURES / "sample.xlsx")


def make_parquet() -> None:
    table = pyarrow.table(
        {
            "id": [1, 2, 3],
            "customer": [{"name": "Ana", "city": "Rio"}, {"name": "Bia", "city": None}, None],
            "amount": [1500.5, 20.0, None],
            "tags": [["a", "b"], [], None],
            "due": [datetime.date(2026, 12, 10), datetime.date(2026, 12, 11), None],
        }
    )
    pyarrow.parquet.write_table(table, FIXTURES / "sample.parquet", compression="snappy")
    empty = pyarrow.table({"id": pyarrow.array([], pyarrow.int64()), "name": pyarrow.array([], pyarrow.string())})
    pyarrow.parquet.write_table(empty, FIXTURES / "empty.parquet")


make_workbook()
make_parquet()
