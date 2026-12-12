#!/usr/bin/env python3
"""Verifica as medições do spike sem ler ou persistir imagens."""
import re
import sys


def verify(lines):
    if not any(line.startswith("sample case=") for line in lines):
        raise ValueError("o cliente ainda não produziu uma miniatura verificável")
    for case in ("sem-desktop", "com-desktop", "minimizada", "outro-desktop", "outro-monitor"):
        samples = [line for line in lines if line.startswith(f"sample case={case} ")]
        if len(samples) != 1 or not re.search(r" valid=[1-9][0-9]* ", samples[0]):
            raise ValueError(f"{case}: falta quadro com a cor da janela pedida")
        if case in ("minimizada", "outro-desktop", "outro-monitor") and not re.search(
            r" changes=(?:[2-9]|[1-9][0-9]+) ", samples[0]
        ):
            raise ValueError(f"{case}: a janela deixou de atualizar")
    for case in ("oito-uma-vez", "oito-continuas"):
        samples = [line for line in lines if line.startswith(f"sample case={case} ")]
        ids = {int(re.search(r" index=(\d+) ", line)[1]) for line in samples}
        if len(samples) != 8 or ids != set(range(8)):
            raise ValueError(f"{case}: faltam as oito janelas distintas")
        for line in samples:
            valid = int(re.search(r" valid=(\d+) ", line)[1])
            changes = int(re.search(r" changes=(\d+) ", line)[1])
            if (case == "oito-uma-vez" and valid != 1) or (
                case == "oito-continuas" and changes < 2
            ):
                raise ValueError(f"{case}: comportamento inesperado: {line}")
    print("verify: declaração, quadros por UUID, estados e oito janelas conferidos")


if __name__ == "__main__":
    try:
        verify(sys.stdin.read().splitlines())
    except ValueError as error:
        sys.exit(str(error))
