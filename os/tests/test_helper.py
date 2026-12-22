import configparser
import io
import json

import pytest

UUID = "2026-12-21-10-00-00-00"


def disk(name, **more):
    return {"name": name, "path": f"/dev/{name}", "pkname": None, "type": "disk", "uuid": None,
            "partlabel": None, "ro": False, "size": 1} | more


def part(name, parent, **more):
    return disk(name, type="part", pkname=parent) | more


def test_boot_disk_is_found_from_disk_or_partition(helper):
    internal = [disk("nvme0n1"), part("nvme0n1p1", "nvme0n1", uuid="abc")]
    whole = [disk("sda", uuid=UUID), part("sda1", "sda", uuid=UUID), *internal]
    only_part = [disk("sda"), part("sda1", "sda", uuid=UUID), *internal]
    assert helper.find_boot_disk(whole, UUID)["name"] == "sda"
    assert helper.find_boot_disk(only_part, UUID)["name"] == "sda"


@pytest.mark.parametrize("devices, wanted", [
    ([disk("sda", uuid=UUID), disk("sdb", uuid=UUID)], UUID),
    ([disk("sr0", type="rom", uuid=UUID)], UUID),
    ([disk("sda", uuid=UUID, ro=True)], UUID),
    ([disk("sda", uuid="other")], UUID),
    ([disk("sda", uuid=UUID)], None),
])
def test_no_disk_is_chosen_when_unsure(helper, devices, wanted):
    assert helper.find_boot_disk(devices, wanted) is None


def test_free_space_counts_the_whole_stick_not_the_old_table(helper):
    table = {"partitiontable": {"sectorsize": 512, "lastlba": 3388032, "partitions": [
        {"start": 64, "size": 2896448}, {"start": 2896512, "size": 491520}]}}
    image = 3388032 * 512
    assert helper.free_bytes(image, table) < 0
    assert helper.free_bytes(image + 1024**3, table) == 1022 * 1024**2


def test_everything_but_the_stick_is_protected(helper):
    devices = [disk("sda"), part("sda1", "sda", uuid=UUID), disk("nvme0n1"),
               part("nvme0n1p1", "nvme0n1"), disk("zram0"), disk("loop0", type="loop")]
    internal = ["/dev/nvme0n1", "/dev/nvme0n1p1"]
    assert helper.disks_to_protect(devices, UUID) == internal
    assert helper.disks_to_protect(devices, None) == ["/dev/sda", "/dev/sda1", *internal]


def test_iso_uuid(helper):
    assert helper.iso_uuid(f"a=b archisosearchuuid={UUID} quiet") == UUID
    assert helper.iso_uuid("notarchisosearchuuid=x") is None


def read_keyfile(text):
    parser = configparser.RawConfigParser()
    parser.read_file(io.StringIO(text))
    return parser


@pytest.mark.parametrize("security, management", [
    ("WPA2", "wpa-psk"), ("WPA2 WPA3", "wpa-psk"), ("WPA3", "sae"), ("WPA1 WPA2", "wpa-psk"),
])
def test_keyfile(helper, security, management):
    parsed = read_keyfile(helper.keyfile("Åsa;=[x]", " a\\b ", security, "id-1"))
    ssid = bytes(int(b) for b in parsed["wifi"]["ssid"].strip(";").split(";")).decode()
    assert ssid == "Åsa;=[x]"
    assert parsed["wifi-security"]["key-mgmt"] == management
    assert parsed["wifi-security"]["psk"] == "\\sa\\\\b\\s"


def test_password_cannot_add_lines_to_the_keyfile(helper):
    text = helper.keyfile("x", "a\n[ipv4]\nmethod=disabled", "WPA2", "id")
    assert text.count("[ipv4]\n") == 1


def test_open_network_has_no_security_section(helper):
    assert "security" not in helper.keyfile("x", "", "", "id")


@pytest.mark.parametrize("security", ["WPA2 802.1X", "WEP"])
def test_unsupported_wifi_is_refused(helper, security):
    with pytest.raises(helper.Failure):
        helper.wifi({"ssid": "x", "password": "y", "security": security})


def test_unknown_command_fails_with_json(helper, capsys):
    assert helper.main(["vrcu-helper", "rm"]) == 1
    assert "error" in json.loads(capsys.readouterr().out)
