"""Check the published books independently of browser layout measurements."""

from pathlib import Path

import pymupdf

BOOKS = Path(__file__).resolve().parents[1]


def check_book(path):
    with pymupdf.open(path) as book:
        pages = set(range(1, len(book) + 1))
        headings = [n for level, title, n in book.get_toc() if level == 1 and title]
        if headings != sorted(pages):
            raise ValueError(f"{path.name} has missing or misplaced bookmarks")

        link_count = 0
        for number, page in enumerate(book, start=1):
            context = f"{path.name} page {number}"
            if abs(page.rect.width - 595.28) > 1 or abs(page.rect.height - 841.89) > 1:
                raise ValueError(f"{context} is not A4")
            text = " ".join(page.get_text().split())
            if len(text) < 50 or "\ufffd" in text:
                raise ValueError(f"{context} has missing or unreadable text")
            if number > 1 and f"{number:02} / {len(book):02}" not in text:
                raise ValueError(f"{context} has an incorrect footer")

            destinations = set()
            for link in page.get_links():
                target = link.get("page", -1) + 1
                if target not in pages or link.get("nameddest", f"p{target}") != f"p{target}":
                    raise ValueError(f"{context} has a bad destination {link}")
                destinations.add(target)
                link_count += 1
            if number == 2 and pages - {1, 2} - destinations:
                raise ValueError(f"{context} has an incomplete table of contents")
            if number > 2 and 2 not in destinations:
                raise ValueError(f"{context} has no link back to contents")
            # Also exercise rasterization of every finished page.
            page.get_pixmap(matrix=pymupdf.Matrix(0.5, 0.5))
        print(f"{path.name} passed with {len(book)} pages and {link_count} internal links")


if __name__ == "__main__":
    for guide in ("Operator_Manual", "Engineering_Handover"):
        check_book(BOOKS / f"Aavin_Aalumai_{guide}.pdf")
