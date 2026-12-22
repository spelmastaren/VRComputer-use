# Klienten i Arch-systemet

`vrcu-client` låter Arch-datorns mus och tangentbord styra värddatorn. Den är en inbyggd del av systemet i `os/` och är inte tänkt att installeras separat. Startskärmarna i `os/` parkopplar, kollar och startar värddatorn, och kör sedan klienten.

| Läge | Kommando | Vad som händer |
|---|---|---|
| Tillägg till VR | `vrcu-client --mode vr` | Skärmarna syns i headsetet, Arch-datorn styr |
| Direktanslutning | `vrcu-client --mode direct` | Värddatorns skärmar visas på Arch-datorn, i helskärm |

Parkoppling görs med `vrcu-client pair --pin <kod> [--server <adress>]`. Utan server letar den på det lokala nätverket.

Efter parkopplingen fungerar allt även från andra nätverk, och IP-adresserna får ändras. Vår server i `server/` hjälper bara enheterna att hitta varandra. Trafiken går direkt mellan dem, så några nätverk släpper inte fram den. Klienten säger då vad användaren kan göra.

## Kortkommandon

| Tangenter | Gör |
|---|---|
| Ctrl+Alt+Shift+Z | Släpper mus och tangentbord till Arch-datorn, eller tar över dem igen |
| Ctrl+Alt+Shift+Vänster/Höger | Visar nästa skärm, om värddatorn har fler skärmar än Arch-datorn |
| Ctrl+Alt+Shift+Q | Avslutar |

Medan klienten styr går alla andra tangenter till värddatorn, också Windows-tangenten och Alt+Tab. Bryts anslutningen kommer mus och tangentbord tillbaka direkt.

Musens rörelser skickas alltid som relativa och utan egen acceleration. Därför behövs ingen inställning när ett spel låser musen.

## Val i direktläget

- `--monitors auto` visar så många skärmar som Arch-datorn har, med huvudskärmen först. `all` visar alla, och `id1,id2` visar bara de valda.
- `--bitrate 80000` ger högre bildkvalitet på ett snabbt nätverk.
- Ljudet kommer från värddatorns huvudskärm, så det hörs bara när den visas.

## För startskärmarna

Klienten skriver en rad i taget på standard out: att den anslutit, kortkommandona, svarstiden var tionde sekund och eventuella problem. Vid fel förklarar sista raden varför.

| Slutkod | Betyder |
|---|---|
| 0 | Användaren avslutade |
| 1 | Fel |
| 10 | Inte parkopplad |
| 11 | Värddatorn gick inte att nå på tre minuter |

Uppgifterna sparas i `$XDG_CONFIG_HOME/vrcu`, i filer som bara användaren kan läsa. Användaren måste vara med i gruppen `input`.

Byggs med `rust`, `pkgconf`, `gcc`, `libinput` och `systemd-libs`. Kör med `libinput`, `systemd-libs`, `moonlight-qt` och `sway`.
