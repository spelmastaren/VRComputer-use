# vrcu-power

Kollar om värddatorn är på och startar den med en SwitchBot Bot. Används av klienten och av Arch-systemet.

Ett tryck på startknappen kan stänga av en dator som är på. Därför gäller alltid:

- Boten trycker bara när datorn är av. Svarar den inte alls går det inte att veta säkert, för den kan ha fått en ny adress. Då krävs `--assume-off`, som betyder att du själv har sett att den är av.
- Efter ett tryck går det tre minuter innan den här enheten kan trycka igen.
- Programmet försöker aldrig trycka en gång till av sig självt.

## Kommandon

| Kommando | Gör |
|---|---|
| `vrcu-power configure` | Sparar token, secret och vilken Bot. Frågar i terminalen, eller läser `{"token","secret","device_id"}` från stdin |
| `vrcu-power check` | Kollar datorn |
| `vrcu-power press` | Trycker en gång |
| `vrcu-power wait` | Väntar tills värdappen svarar |

Alla utom `configure` använder den parkopplade datorn, eller adressen i `--host`.

## Slutkoder

| Kod | Betyder |
|---|---|
| 0 | Klart, eller datorn är på och värdappen svarar |
| 1 | Datorn är av |
| 2 | SwitchBot är inte inställt |
| 3 | Datorn är på men värdappen svarar inte |
| 4 | Går inte att avgöra |
| 5 | Trycket stoppades: datorn är inte säkert av, eller Boten tryckte nyss |
| 6 | Något gick fel, beskrivet på standard error |
| 10 | Ingen dator är parkopplad |

## Vad som behövs

En SwitchBot Bot i läget "Press", kopplad till en SwitchBot-hubb med molntjänsten på.

Uppgifterna sparas i systemets nyckelring. Finns ingen sparas de i `~/.config/vrcu/` i en fil som bara du kan läsa. Med `VRCU_SECRET_STORE=file` används alltid filen.
