"""Alkove Spot: typed wake words for ESPHome, in place of micro_wake_word (alkove/integrations/esphome)."""
import hashlib
import json
from pathlib import Path
import shutil
import wave

from esphome import automation, external_files
import esphome.codegen as cg
from esphome.components import esp32, microphone
import esphome.config_validation as cv
from esphome.const import CONF_ID, CONF_MICROPHONE, CONF_MODEL
from esphome.core import CORE

CODEOWNERS = ["@edbrdi"]
DEPENDENCIES = ["esp32", "psram"]
AUTO_LOAD = ["ring_buffer"]

CONF_BUNDLE = "bundle"
CONF_LIBRARY = "library"
CONF_WORDS = "words"
CONF_NAME = "name"
CONF_PHONEMES = "phonemes"
CONF_IDS = "ids"
CONF_P = "p"
CONF_FRENCH = "french"
CONF_THRESHOLDS = "thresholds"
CONF_ANYWHERE = "anywhere"
CONF_PAUSE = "pause"
CONF_CONTEXT = "context"
CONF_STEPS_PER_CALL = "steps_per_call"
CONF_TASK_CORE = "task_core"
CONF_TASK_STACK_IN_PSRAM = "task_stack_in_psram"
CONF_TEST_AUDIO = "test_audio"
CONF_LOG_SCORES = "log_scores"
CONF_ON_WAKE_WORD_DETECTED = "on_wake_word_detected"
CONF_SPEECH = "speech"
CONF_CONFIDENCE = "confidence"
CONF_EXIT_CONFIDENCE = "exit_confidence"
CONF_START = "start"
CONF_STOP = "stop"
CONF_ON_SPEECH_START = "on_speech_start"
CONF_ON_SPEECH_END = "on_speech_end"
CONF_TEXT = "text"
CONF_LANG = "lang"
DOMAIN = "alkove_spot"
RELEASES = "https://github.com/alkove-ai/alkove/releases/download/esphome-v{version}/"
LANGS = ("fr", "en", "es", "pt", "it", "ca", "ro", "de", "nl", "pl", "sv")

alkove_spot_ns = cg.esphome_ns.namespace("alkove_spot")
AlkoveSpot = alkove_spot_ns.class_("AlkoveSpot", cg.Component)
StartAction = alkove_spot_ns.class_("StartAction", automation.Action)
StopAction = alkove_spot_ns.class_("StopAction", automation.Action)
IsRunningCondition = alkove_spot_ns.class_("IsRunningCondition", automation.Condition)

CONTEXTS = {"pause": 0, "anywhere": 1, "both": 2}

VARIANT_SCHEMA = cv.Schema(
    {
        cv.Required(CONF_IDS): cv.All(cv.ensure_list(cv.int_range(1, 65)), cv.Length(min=1)),
        cv.Optional(CONF_P, default=1.0): cv.float_range(0, 1),
        cv.Optional(CONF_FRENCH, default=False): cv.boolean,
    }
)


def _compile(word):
    """A word given as text: compiled by alkove-esphome on the machine that builds the firmware (pip install alkove-esphome)."""
    try:
        import alkove
        from alkove_esphome import compile_word
    except ImportError as e:
        raise cv.Invalid("A word given as text needs the alkove-esphome Python package where ESPHome runs (pip install alkove-esphome); else paste the word compiled by: uvx alkove-esphome \"your word\" --lang en") from e
    text = word[CONF_TEXT]
    try:
        compiled = compile_word(text, word[CONF_LANG], word.get(CONF_NAME))
    except alkove.AlkoveError as e:
        raise cv.Invalid(f'"{text}": {e}') from e
    t = {**compiled[CONF_THRESHOLDS], **word.get(CONF_THRESHOLDS, {})}
    return {CONF_NAME: compiled[CONF_NAME], CONF_LANG: compiled[CONF_LANG], CONF_PHONEMES: compiled[CONF_PHONEMES], CONF_THRESHOLDS: {CONF_ANYWHERE: t[CONF_ANYWHERE], CONF_PAUSE: t[CONF_PAUSE]}}


THRESHOLDS_SCHEMA = cv.Schema({cv.Optional(CONF_ANYWHERE): cv.float_range(-2.9, -0.6), cv.Optional(CONF_PAUSE): cv.float_range(-2.9, -0.6)})

TEXT_WORD_SCHEMA = cv.All(
    cv.Schema(
        {
            cv.Required(CONF_TEXT): cv.string_strict,
            cv.Required(CONF_LANG): cv.one_of(*LANGS, lower=True),
            cv.Optional(CONF_NAME): cv.string_strict,
            cv.Optional(CONF_THRESHOLDS): THRESHOLDS_SCHEMA,
        }
    ),
    _compile,
)

COMPILED_WORD_SCHEMA = cv.Schema(
    {
        cv.Required(CONF_NAME): cv.string_strict,
        cv.Required(CONF_LANG): cv.one_of(*LANGS, lower=True),
        cv.Required(CONF_PHONEMES): cv.All(cv.ensure_list(VARIANT_SCHEMA), cv.Length(min=1)),
        cv.Required(CONF_THRESHOLDS): cv.Schema({cv.Required(CONF_ANYWHERE): cv.float_, cv.Required(CONF_PAUSE): cv.float_}),
    }
)


# the SDK's speech decision on Spot's speech head, the SDK's defaults
SPEECH_SCHEMA = cv.Schema(
    {
        cv.Optional(CONF_CONFIDENCE, default=0.7): cv.float_range(0, 1),
        cv.Optional(CONF_EXIT_CONFIDENCE, default=0.4): cv.float_range(0, 1),
        cv.Optional(CONF_START, default="200ms"): cv.positive_time_period_milliseconds,
        cv.Optional(CONF_STOP, default="600ms"): cv.positive_time_period_milliseconds,
    }
)


def WORD_SCHEMA(value):
    return TEXT_WORD_SCHEMA(value) if isinstance(value, dict) and CONF_TEXT in value else COMPILED_WORD_SCHEMA(value)


CONFIG_SCHEMA = cv.All(
    cv.Schema(
        {
            cv.GenerateID(): cv.declare_id(AlkoveSpot),
            cv.Optional(CONF_MICROPHONE): microphone.microphone_source_schema(min_bits_per_sample=16, max_bits_per_sample=16, min_channels=1, max_channels=1),
            cv.Optional(CONF_BUNDLE): cv.directory,
            cv.Optional(CONF_MODEL): cv.file_,
            cv.Optional(CONF_LIBRARY): cv.file_,
            cv.Required(CONF_WORDS): cv.All(cv.ensure_list(WORD_SCHEMA), cv.Length(min=1)),
            cv.Optional(CONF_CONTEXT, default="pause"): cv.one_of(*CONTEXTS, lower=True),
            cv.Optional(CONF_STEPS_PER_CALL, default=8): cv.int_range(1, 8),
            # ESPHome's loop runs on core 1
            cv.Optional(CONF_TASK_CORE, default=0): cv.int_range(0, 1),
            # 16 KB of internal RAM back for a device short of it (the Voice PE's speaker DMA)
            cv.Optional(CONF_TASK_STACK_IN_PSRAM, default=False): cv.boolean,
            cv.Optional(CONF_TEST_AUDIO): cv.file_,
            # each second's best score above -3, to set the thresholds on this device
            cv.Optional(CONF_LOG_SCORES, default=False): cv.boolean,
            cv.Optional(CONF_ON_WAKE_WORD_DETECTED): automation.validate_automation(single=True),
            cv.Optional(CONF_SPEECH): SPEECH_SCHEMA,
            cv.Optional(CONF_ON_SPEECH_START): automation.validate_automation(single=True),
            cv.Optional(CONF_ON_SPEECH_END): automation.validate_automation(single=True),
        }
    ).extend(cv.COMPONENT_SCHEMA),
    cv.only_on_esp32,
    lambda c: _one_lang(c),
    lambda c: _from_bundle(c),
)


def _one_lang(config):
    langs = sorted({w[CONF_LANG] for w in config[CONF_WORDS]})
    if len(langs) > 1:
        raise cv.Invalid(f"alkove_spot runs one language per device (one language's Spot fits in its PSRAM), and these words are in {', '.join(langs)}: keep the words of one language")
    return config


def _sha256(path: Path) -> str | None:
    return hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None


def _from_bundle(config):
    """the library and the words' language's model from a local bundle (dist.sh), else from the release bundle.json names, both checked by sha256, unless given one by one."""
    if CONF_MODEL in config and CONF_LIBRARY in config:
        return config
    if CONF_BUNDLE in config:
        root = Path(config[CONF_BUNDLE])
        try:
            manifest = json.loads((root / "manifest.json").read_text())
        except (OSError, ValueError) as e:
            raise cv.Invalid(f"{root}: no readable manifest.json") from e
    else:
        manifest = json.loads((Path(__file__).parent / "bundle.json").read_text())
        url = RELEASES.format(version=manifest["version"])
        root = external_files.compute_local_file_path(DOMAIN, url)
        files = _files(manifest, config)
        stale = [f["file"] for f in files.values() if _sha256(root / f["file"]) != f["sha256"]]
        for name in stale:
            (root / name).unlink(missing_ok=True)
            external_files.download_content(url + name, root / name, allow_stale=False, return_content=False)
    for conf, f in _files(manifest, config).items():
        path = root / f["file"]
        if _sha256(path) != f["sha256"]:
            raise cv.Invalid(f"{path}: missing, or not the file the manifest names (sha256)")
        config.setdefault(conf, str(path))
    return config


def _files(manifest, config):
    lang = config[CONF_WORDS][0][CONF_LANG]
    if lang not in manifest["models"]:
        raise cv.Invalid(f"no Spot model for {lang} in bundle {manifest['version']}")
    return {CONF_LIBRARY: manifest["library"], CONF_MODEL: manifest["models"][lang]}


def FINAL_VALIDATE_SCHEMA(config):
    if CONF_MICROPHONE in config:
        microphone.final_validate_microphone_source_schema("alkove_spot", sample_rate=16000)(config[CONF_MICROPHONE])
    return config


def _test_pcm(path: Path) -> bytes:
    with wave.open(str(path), "rb") as w:
        if w.getnchannels() != 1 or w.getsampwidth() != 2 or w.getframerate() != 16000:
            raise cv.Invalid(f"{path}: test_audio must be 16 kHz mono 16-bit WAV")
        return w.readframes(w.getnframes())


async def to_code(config):
    # the ESP-IDF component: the Rust library, its header, the model and the test audio, built from idf/
    here = Path(__file__).parent
    idf = Path(CORE.relative_build_path("alkove_spot_idf"))
    shutil.rmtree(idf, ignore_errors=True)
    shutil.copytree(here / "idf", idf)
    (idf / "lib").mkdir()
    (idf / "include").mkdir()
    (idf / "data").mkdir()
    shutil.copy(config[CONF_LIBRARY], idf / "lib" / "libalkove_spot_esp.a")
    shutil.copy(here.parent.parent / "lib" / "include" / "alk_spot.h", idf / "include")
    shutil.copy(config[CONF_MODEL], idf / "data" / "model.mcu")
    (idf / "data" / "test.pcm").write_bytes(_test_pcm(Path(config[CONF_TEST_AUDIO])) if CONF_TEST_AUDIO in config else b"")
    esp32.add_idf_component(name="alkove_spot_idf", path=str(idf))
    esp32.add_idf_component(name="espressif/esp-nn", ref="1.4.1")

    var = cg.new_Pvariable(config[CONF_ID])
    await cg.register_component(var, config)

    if CONF_MICROPHONE in config:
        cg.add_define("USE_ALKOVE_SPOT_MICROPHONE")
        mic_source = await microphone.microphone_source_to_code(config[CONF_MICROPHONE])
        cg.add(var.set_microphone_source(mic_source))

    for word in config[CONF_WORDS]:
        th = word[CONF_THRESHOLDS]
        for v in word[CONF_PHONEMES]:
            cg.add(var.add_variant(word[CONF_NAME], cg.std_vector.template(cg.uint32)(v[CONF_IDS]), v[CONF_P], v[CONF_FRENCH], th[CONF_ANYWHERE], th[CONF_PAUSE]))
    cg.add(var.set_context(CONTEXTS[config[CONF_CONTEXT]]))
    cg.add(var.set_steps_per_call(config[CONF_STEPS_PER_CALL]))
    cg.add(var.set_task_core(config[CONF_TASK_CORE]))
    cg.add(var.set_task_stack_in_psram(config[CONF_TASK_STACK_IN_PSRAM]))
    cg.add(var.set_self_test(CONF_TEST_AUDIO in config))
    cg.add(var.set_log_scores(config[CONF_LOG_SCORES]))

    if CONF_SPEECH in config or CONF_ON_SPEECH_START in config or CONF_ON_SPEECH_END in config:
        cg.add_define("USE_ALKOVE_SPOT_SPEECH")
        sp = config.get(CONF_SPEECH) or SPEECH_SCHEMA({})
        cg.add(var.set_speech(sp[CONF_CONFIDENCE], sp[CONF_EXIT_CONFIDENCE], sp[CONF_START].total_milliseconds / 1000, sp[CONF_STOP].total_milliseconds / 1000))
        for conf, trigger in ((CONF_ON_SPEECH_START, var.get_speech_start_trigger()), (CONF_ON_SPEECH_END, var.get_speech_end_trigger())):
            if conf in config:
                await automation.build_automation(trigger, [], config[conf])

    if on_wake := config.get(CONF_ON_WAKE_WORD_DETECTED):
        await automation.build_automation(var.get_wake_word_detected_trigger(), [(cg.std_string, "wake_word")], on_wake)


SPOT_ACTION_SCHEMA = cv.Schema({cv.GenerateID(): cv.use_id(AlkoveSpot)})


@automation.register_action("alkove_spot.start", StartAction, SPOT_ACTION_SCHEMA)
@automation.register_action("alkove_spot.stop", StopAction, SPOT_ACTION_SCHEMA)
async def spot_action_to_code(config, action_id, template_arg, args):
    var = cg.new_Pvariable(action_id, template_arg)
    await cg.register_parented(var, config[CONF_ID])
    return var


@automation.register_condition("alkove_spot.is_running", IsRunningCondition, SPOT_ACTION_SCHEMA)
async def spot_running_to_code(config, condition_id, template_arg, args):
    var = cg.new_Pvariable(condition_id, template_arg)
    await cg.register_parented(var, config[CONF_ID])
    return var
