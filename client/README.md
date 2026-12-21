# Klientappen

`vrcu-client` låter den här datorns mus och tangentbord styra värddatorn.

| Läge | Kommando | Vad som händer |
|---|---|---|
| Tillägg till VR | `vrcu-client --mode vr` | Skärmarna syns i headsetet, du styr härifrån |
| Direktanslutning | `vrcu-client --mode direct` | Datorns skärmar visas här, i helskärm |

Klienten fungerar på Linux. Windows stöds inte än.

## Kom igång

1. Installera det som behövs. På Arch: `libinput`, `systemd-libs` och `moonlight-qt`. För att bygga behövs också `rust` och `pkgconf`.
2. Ge dig själv rätt att läsa mus och tangentbord: `sudo usermod -aG input $USER`. Logga sedan ut och in. Alla program du kör får då samma rätt.
3. Bygg: `cargo build --release` i den här mappen.
4. Parkoppla: `vrcu-client pair --host <adress>`. Skriv koden som visas i datorns app.
5. Starta med något av kommandona ovan. Kör klienten i en terminal.

Vill du kunna starta datorn med SwitchBot, kör `vrcu-power configure` (finns i `shared/switchbot`).

## Kortkommandon

| Tangenter | Gör |
|---|---|
| Ctrl+Alt+Shift+Z | Släpper mus och tangentbord till den här datorn, eller tar över dem igen |
| Ctrl+Alt+Shift+Vänster/Höger | Visar nästa skärm, om datorn har fler skärmar än du har här |
| Ctrl+Alt+Shift+Q | Avslutar |

Medan klienten styr går alla andra tangenter till datorn, också Windows-tangenten och Alt+Tab. Bryts anslutningen får du tillbaka mus och tangentbord direkt.

## Spel med låst mus

Klienten skickar alltid musens rörelser som relativa och utan egen acceleration. Därför behövs ingen inställning när ett spel låser musen.

## Val i direktläget

- `--monitors auto` visar så många skärmar som du har här, med huvudskärmen först. `all` visar alla, och `id1,id2` visar bara de du väljer.
- `--bitrate 80000` ger högre bildkvalitet på ett snabbt nätverk.
- `--moonlight-arg=--no-vsync` skickar ett val vidare till Moonlight. Just det valet sänker fördröjningen, men bilden kan rivas.
- Ljudet kommer från datorns huvudskärm, så det hörs bara när den visas.

## Slutkoder

| Kod | Betyder |
|---|---|
| 0 | Användaren avslutade |
| 1 | Fel, beskrivet på standard error |
| 10 | Inte parkopplad |
| 11 | Datorn går inte att nå |
