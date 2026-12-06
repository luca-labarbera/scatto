# Extract headlines from a saved HTML page

This example reads the saved ANSA Politics index, decodes UTF-8, and prints
the number of matches followed by each link and title in document order.
The selector targets the links inside the latest news list. The HTML
parser keeps the relative URLs and preserves whitespace in text nodes.

Run the following from the example directory with a Scatto toolchain that
supports `std.html`:

```sh
mkdir -p data
curl --fail --location --max-filesize 1048576 \
  https://www.ansa.it/sito/notizie/politica/politica.shtml \
  --output data/page.html
scatto run --allow filesystem_read
```

The download is separate from the Scatto program. The program reads only the
saved file under `data`. ANSA can change its markup or stories over time.
