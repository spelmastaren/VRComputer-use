# Arch-systemet

Klienten i projektet: ett eget operativsystem, byggt på Arch Linux, som startar en dator direkt in i
anslutningen till värddatorn. Det körs från ett USB-minne.

1. **Logga in.** Första gången väljer du ett lösenord.
2. **Nätverk.** Välj wifi. Hoppas över om en kabel eller ett sparat nätverk redan fungerar.
3. **Läge.** Tillsammans med VR, eller direktanslutning.
4. **Datorn.** Systemet kollar om värddatorn är på. Är den av visas *Starta datorn*, som trycker en
   gång med SwitchBot och sedan väntar i upp till tre minuter. Går det inte att avgöra, vilket är
   vanligt på ett annat nätverk, måste du först bekräfta att datorn är av.
   Första gången paras datorerna ihop med en kod som värdappen visar. På ett annat nätverk behövs
   också serveradressen som står bredvid koden.
5. **Anslut.** Bilden, musen och tangentbordet kopplas till värddatorn. När du kopplar från kommer du tillbaka till lägesvalet.

Datorn lämnas som den var. Systemet skrivskyddar datorns egna diskar och BIOS-inställningar när det
startar, använder inte växlingsutrymmet där och skriver inte om datorns klocka. Dra ut USB-minnet när
datorn är avstängd, så startar den som vanligt.

## Var uppgifterna finns

Vid första starten skapas en LUKS-krypterad partition, `vrcu-data`, på det lediga utrymmet på samma
USB-minne. Inloggningslösenordet låser upp den. Där sparas wifi-lösenord, SwitchBot-uppgifter och
nycklarna till värddatorn. Inget av det finns i repot eller i avbilden. Ett glömt lösenord kan inte
återställas, bara ersättas, och då raderas uppgifterna. Att skriva en ny avbild till minnet kan också
göra att de försvinner.

## Bygga

På en dator med Docker:

    docker run --rm --privileged -v "$PWD:/src" archlinux:latest /src/os/build.sh

Avbilden hamnar i `os/out/`. GitHub bygger den också för varje pull request och startar den i en
virtuell dator (`.github/workflows/os-image.yml`). Där ligger den som filen `vrcu-os`.

Anslutningsdelen kommer från `client/` och `shared/`. Ligger de någon annanstans anges mappen med
`CLIENT_SOURCE`. Saknas de används ersättare från `placeholder/`, och skärmarna visar att det är en
testversion.

## Prova på riktig hårdvara

1. Skriv `.iso`-filen till ett USB-minne på minst 8 GB med Rufus (välj **DD-läge**), balenaEtcher
   eller `dd`. Minnet raderas.
2. Ändra detta en gång i datorns BIOS. Datorn måste ha UEFI.
   - **Secure Boot: av.** Använder datorn BitLocker eller enhetskryptering, spara först
     återställningsnyckeln från <https://account.microsoft.com/devices/recoverykey>. Windows kan fråga
     efter den.
   - **USB först i startordningen**, före Windows Boot Manager. Då startar systemet av sig självt när
     minnet sitter i.
   - **Fast Boot: av**, om USB-minnet inte hittas.
3. Välj lösenord, anslut till wifi och starta om. Kontrollera att lösenordet och nätverket finns kvar.

## Begränsningar

- Wifi med användarnamn (802.1X, till exempel eduroam), WEP, dolda nätverk och inloggningssidor på
  hotell stöds inte.
- Nvidia-kort använder den öppna drivrutinen nouveau, så videoavkodningen kan bli långsam.

## Delar

| Fil | Uppgift |
|---|---|
| `app/vrcu_start/flow.py` | Ordningen på skärmarna och regeln om ett enda tryck |
| `app/vrcu_start/backend.py` | Kommandon till systemet, klienten och `vrcu-power` |
| `app/vrcu_start/ui.py` | Skärmarna (GTK 4) |
| `bin/vrcu-helper` | Det enda som körs som root: kryptering och wifi |
| `profile/` | archiso-profilen |

Tester: `python3 -m pytest os/tests`. Bilder av alla skärmar: `os/tests/screens.sh <mapp>`. Hela
avbilden i en virtuell dator: `os/tests/vm.py <avbild.iso> <mapp>`. Med `--host <mapp>`, där
`vrcu-host` och `vrcu-server` ligger, provas också parkoppling och styrning mot en låtsasvärd.
