import importlib.machinery
import importlib.util
import sys
from pathlib import Path

import pytest

OS_DIR = Path(__file__).parent.parent
sys.path.insert(0, str(OS_DIR / "app"))


@pytest.fixture(scope="session")
def helper():
    path = str(OS_DIR / "bin" / "vrcu-helper")
    loader = importlib.machinery.SourceFileLoader("vrcu_helper", path)
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader("vrcu_helper", loader))
    sys.dont_write_bytecode = True
    loader.exec_module(module)
    return module
