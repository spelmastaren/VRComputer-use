# vrcu-power

Kollar om värddatorn är på och startar den med en SwitchBot Bot. Används av klienten och av Arch-systemet.

Ett tryck på startknappen kan stänga av en dator som är på. Därför gäller alltid:

- Boten trycker bara när datorn ser ut att vara av: anslutningsservern svarar men inte datorn. En dator som är på men saknar internet, eller vars värdapp inte är igång, ser likadan ut. Fråga därför alltid en människa före `press`.
- Svarar inte servern heller går det inte att avgöra. Då krävs `--assume-off`, som betyder att du själv har sett att datorn är av.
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

`check` svarar direkt när datorn är på. Annars kan det ta upp till 25 sekunder att vara säker.

Kör inte `vrcu-power` samtidigt som `vrcu-client` på samma enhet. De delar nyckel och kan störa varandras anslutning.

## Slutkoder

| Kod | Betyder |
|---|---|
| 0 | Klart, eller datorn är på och värdappen svarar |
| 1 | Datorn svarar inte och ser ut att vara av |
| 2 | SwitchBot är inte inställt |
| 3 | Datorn är på men går inte att ansluta till. Orsaken står på standard error |
| 4 | Går inte att avgöra |
| 5 | Trycket stoppades: datorn är inte säkert av, eller Boten tryckte nyss |
| 6 | Något gick fel, beskrivet på standard error |
| 10 | Ingen dator är parkopplad |

## Vad som behövs

En SwitchBot Bot i läget "Press", kopplad till en SwitchBot-hubb med molntjänsten på.

Uppgifterna sparas i systemets nyckelring. Finns ingen sparas de i `~/.config/vrcu/` i en fil som bara du kan läsa. Med `VRCU_SECRET_STORE=file` används alltid filen.
