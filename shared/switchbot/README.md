# vrcu-power

Kollar om värddatorn är på och startar den med en SwitchBot Bot. Startskärmarna i `os/` kör programmet.

Ett tryck på startknappen kan stänga av en dator som är på. Därför gäller alltid:

- Boten trycker bara när datorn ser ut att vara av: anslutningsservern svarar men inte datorn. En dator som är på men saknar internet, eller vars värdapp inte är igång, ser likadan ut. Fråga därför alltid en människa före `press`.
- Svarar inte servern heller går det inte att avgöra. Då krävs `--assume-off`, som betyder att användaren själv har sett att datorn är av.
- Efter ett tryck går det tre minuter innan samma enhet kan trycka igen.
- Programmet försöker aldrig trycka en gång till av sig självt.

## Kommandon

| Kommando | Gör |
|---|---|
| `vrcu-power check` | Kollar den parkopplade datorn |
| `vrcu-power press [--assume-off]` | Kollar igen och trycker en gång |
| `vrcu-power bots` | Läser `{"token","secret"}` från stdin och skriver kontots Botar som JSON: `[{"device_id","device_name","device_type"}]` |
| `vrcu-power configure` | Sparar `{"token","secret","device_id"}` från stdin |

`check` svarar direkt när datorn är på. Annars kan det ta upp till 25 sekunder att vara säker.

Kör inte `vrcu-power` samtidigt som `vrcu-client`. De delar nyckel och kan störa varandras anslutning.

## Slutkoder

Vid allt utom 0 förklarar sista raden på standard error varför, på svenska.

| Kod | Betyder |
|---|---|
| 0 | Klart, eller datorn är på |
| 1 | Datorn svarar inte och ser ut att vara av |
| 2 | SwitchBot är inte inställt |
| 3 | Datorn är på men går inte att ansluta till |
| 4 | Går inte att avgöra |
| 5 | Trycket stoppades: datorn är inte säkert av, eller Boten tryckte nyss |
| 6 | Något gick fel |
| 10 | Ingen dator är parkopplad |

Det behövs en SwitchBot Bot i läget "Press", kopplad till en SwitchBot-hubb med molntjänsten på.
