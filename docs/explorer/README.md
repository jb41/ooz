# Magazyn forków agentów: źródła wizualizacji

Wizualizacja: https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn (wersja 5, 17.11.2026: nazwy binarek ooz, oozd, ooz-proxy, ooz-world-*, ooz-bridge).

- `gen.py` generuje przykładowy magazyn (część A: Claude Code w pudełku, fork ×3, sędzia; część B: Hermes z budzikiem
  i dzwonkiem) i wstawia dane do szablonu.
- `template.html` to strona: graf, inspektor rekordów, historia, pliki na dysku, kanały, budzik, bloby.

```sh
python3 -I gen.py template.html magazyn-forkow.html
```

Wynik to samodzielny plik HTML (fonty z Google Fonts, reszta w środku). ID, hashe, treści i kwoty są wymyślone.
