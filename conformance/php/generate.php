<?php

declare(strict_types=1);

require __DIR__ . '/vendor/autoload.php';

use JsonSchema\Constraints\Constraint;
use JsonSchema\Constraints\Factory;
use JsonSchema\DraftIdentifiers;
use JsonSchema\Entity\JsonPointer;
use JsonSchema\SchemaStorage;
use JsonSchema\Uri\Retrievers\PredefinedArray;
use JsonSchema\Uri\UriResolver;
use JsonSchema\Uri\UriRetriever;
use JsonSchema\Validator;

date_default_timezone_set('UTC');

$casesDir = dirname(__DIR__) . '/cases';
$fixturesDir = dirname(__DIR__) . '/fixtures';

if (!is_dir($fixturesDir)) {
    mkdir($fixturesDir, 0755, true);
}

$modeMap = [
    'none' => Constraint::CHECK_MODE_NONE,
    'normal' => Constraint::CHECK_MODE_NORMAL,
    'type_cast' => Constraint::CHECK_MODE_TYPE_CAST,
    'coerce_types' => Constraint::CHECK_MODE_COERCE_TYPES,
    'apply_defaults' => Constraint::CHECK_MODE_APPLY_DEFAULTS,
    'exceptions' => Constraint::CHECK_MODE_EXCEPTIONS,
    'disable_format' => Constraint::CHECK_MODE_DISABLE_FORMAT,
    'early_coerce' => Constraint::CHECK_MODE_EARLY_COERCE,
    'only_required_defaults' => Constraint::CHECK_MODE_ONLY_REQUIRED_DEFAULTS,
    'validate_schema' => Constraint::CHECK_MODE_VALIDATE_SCHEMA,
    'strict' => Constraint::CHECK_MODE_STRICT,
];

$draftMap = [
    'draft3' => DraftIdentifiers::DRAFT_3,
    'draft4' => DraftIdentifiers::DRAFT_4,
    'draft6' => DraftIdentifiers::DRAFT_6,
    'draft7' => DraftIdentifiers::DRAFT_7,
    'draft2019-09' => DraftIdentifiers::DRAFT_2019_09,
];

$caseFiles = glob($casesDir . '/*.json');
if ($caseFiles === false) {
    fwrite(STDERR, "Failed to read cases directory\n");
    exit(1);
}
sort($caseFiles);

// Clean stale generated JSON files in fixturesDir before regenerating
foreach (glob($fixturesDir . '/*.json') ?: [] as $existing) {
    unlink($existing);
}

$manifestFiles = [];
$totalCases = 0;

foreach ($caseFiles as $caseFile) {
    $basename = basename($caseFile);
    $raw = file_get_contents($caseFile);
    if ($raw === false) {
        fwrite(STDERR, "Failed to read {$caseFile}\n");
        exit(1);
    }

    $decoded = json_decode($raw, false, 512, JSON_THROW_ON_ERROR);
    $results = [];

    foreach ($decoded->cases as $case) {
        $kind = $case->kind ?? 'validate';
        if ($kind === 'validate') {
            $results[] = runValidateCase($case, $modeMap, $draftMap);
        } elseif ($kind === 'json_pointer') {
            $results[] = runJsonPointerCase($case);
        } elseif ($kind === 'uri_resolve') {
            $results[] = runUriResolveCase($case);
        } else {
            fwrite(STDERR, "Unknown case kind '{$kind}' in {$basename} ({$case->id})\n");
            exit(1);
        }
        $totalCases++;
    }

    $output = [
        'schema' => 1,
        'cases' => $results,
    ];

    $encoded = json_encode(
        $output,
        JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR
    ) . "\n";

    file_put_contents($fixturesDir . '/' . $basename, $encoded);
    $manifestFiles[] = $basename;
}

$composerLock = json_decode(
    (string) file_get_contents(__DIR__ . '/composer.lock'),
    true,
    512,
    JSON_THROW_ON_ERROR
);
$packages = [];
foreach ($composerLock['packages'] ?? [] as $pkg) {
    $packages[$pkg['name']] = $pkg['version'];
}
ksort($packages);

$extensions = [
    'filter' => (string) phpversion('filter'),
    'intl' => (string) phpversion('intl'),
    'json' => (string) phpversion('json'),
];
ksort($extensions);

$manifest = [
    'format_version' => 1,
    'generator' => 'conformance/php/generate.php',
    'php' => PHP_VERSION,
    'extensions' => $extensions,
    'packages' => $packages,
    'files' => $manifestFiles,
    'case_count' => $totalCases,
];

file_put_contents(
    $fixturesDir . '/manifest.json',
    json_encode(
        $manifest,
        JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR
    ) . "\n"
);

/**
 * @param array<string, int> $modeMap
 * @param array<string, string> $draftMap
 * @return array<string, mixed>
 */
function runValidateCase(object $case, array $modeMap, array $draftMap): array
{
    $modes = $case->modes ?? ['normal'];
    $checkMode = 0;
    foreach ($modes as $modeName) {
        if (!array_key_exists($modeName, $modeMap)) {
            throw new RuntimeException("Unknown check mode '{$modeName}' in case {$case->id}");
        }
        $checkMode |= $modeMap[$modeName];
    }

    // Build an isolated retriever that only serves predefined schemas (no network/disk access
    // except package:// meta-schemas bundled inside justinrainbow/json-schema).
    $uriRetriever = new UriRetriever();
    $predefined = [];
    if (isset($case->predefined_schemas) && is_object($case->predefined_schemas)) {
        foreach (get_object_vars($case->predefined_schemas) as $uri => $schemaObj) {
            $predefined[$uri] = json_encode($schemaObj, JSON_THROW_ON_ERROR);
        }
    }

    // If validate_schema is NOT requested and we have predefined schemas, use PredefinedArray retriever
    // so external refs only resolve from predefined_schemas. When validate_schema IS requested,
    // keep the default FileGetContents retriever for package:// meta-schemas while registering
    // predefined schemas directly into SchemaStorage.
    if (!($checkMode & Constraint::CHECK_MODE_VALIDATE_SCHEMA)) {
        $uriRetriever->setUriRetriever(new PredefinedArray($predefined));
    }

    $schemaStorage = new SchemaStorage($uriRetriever);
    if (isset($case->predefined_schemas) && is_object($case->predefined_schemas)) {
        foreach (get_object_vars($case->predefined_schemas) as $uri => $schemaObj) {
            $cloned = json_decode(json_encode($schemaObj, JSON_THROW_ON_ERROR), false, 512, JSON_THROW_ON_ERROR);
            $schemaStorage->addSchema($uri, $cloned);
        }
    }

    $factory = new Factory($schemaStorage, $uriRetriever, $checkMode);
    if (isset($case->default_dialect) && is_string($case->default_dialect)) {
        if (!array_key_exists($case->default_dialect, $draftMap)) {
            throw new RuntimeException("Unknown default_dialect '{$case->default_dialect}' in case {$case->id}");
        }
        $factory->setDefaultDialect($draftMap[$case->default_dialect]);
    }

    $validator = new Validator($factory);

    $useAssocData = (bool) ($case->assoc_data ?? false);
    $dataJson = json_encode($case->data, JSON_THROW_ON_ERROR);
    $data = json_decode($dataJson, $useAssocData, 512, JSON_THROW_ON_ERROR);

    $omitSchema = (bool) ($case->omit_schema ?? false);
    $schema = null;
    if (!$omitSchema) {
        $schemaJson = json_encode($case->schema, JSON_THROW_ON_ERROR);
        $schema = json_decode($schemaJson, false, 512, JSON_THROW_ON_ERROR);
    }

    $method = $case->method ?? 'validate';
    $exceptionClass = null;
    $exceptionMessage = null;
    $errorMask = 0;

    try {
        if ($method === 'check') {
            $errorMask = $validator->check($data, $schema);
        } elseif ($method === 'coerce') {
            $errorMask = $validator->coerce($data, $schema);
        } elseif ($method === 'validate_twice_reset') {
            $validator->validate($data, $schema, $checkMode);
            $validator->reset();
            $secondData = json_decode(json_encode($case->second_data, JSON_THROW_ON_ERROR), false, 512, JSON_THROW_ON_ERROR);
            $errorMask = $validator->validate($secondData, $schema, $checkMode);
            $data = $secondData;
        } else {
            $errorMask = $validator->validate($data, $schema, $checkMode);
        }
    } catch (\Throwable $e) {
        $shortClass = (new \ReflectionClass($e))->getShortName();
        $exceptionClass = $shortClass;
        $exceptionMessage = $e->getMessage();
    }

    $errors = [];
    foreach (array_values($validator->getErrors()) as $err) {
        $constraintName = is_array($err['constraint']) ? (string) $err['constraint']['name'] : (string) $err['constraint'];
        $errors[] = [
            'property' => (string) ($err['property'] ?? ''),
            'pointer' => (string) ($err['pointer'] ?? ''),
            'message' => (string) ($err['message'] ?? ''),
            'constraint' => $constraintName,
            'context' => (int) ($err['context'] ?? Validator::ERROR_DOCUMENT_VALIDATION),
        ];
    }

    $expectException = (bool) ($case->expect_exception ?? false);
    if ($exceptionClass !== null && !$expectException) {
        throw new RuntimeException(
            "Unexpected exception {$exceptionClass} in case {$case->id}: {$exceptionMessage}"
        );
    }

    $inputSpec = [
        'data' => json_decode($dataJson, false, 512, JSON_THROW_ON_ERROR),
        'schema' => $omitSchema ? null : json_decode(json_encode($case->schema, JSON_THROW_ON_ERROR), false, 512, JSON_THROW_ON_ERROR),
        'modes' => array_values($modes),
        'default_dialect' => $case->default_dialect ?? null,
        'predefined_schemas' => $case->predefined_schemas ?? new \stdClass(),
        'omit_schema' => $omitSchema,
        'assoc_data' => $useAssocData,
        'method' => $method,
        'expect_exception' => $expectException,
    ];
    if (isset($case->second_data)) {
        $inputSpec['second_data'] = $case->second_data;
    }

    return [
        'id' => $case->id,
        'ability' => $case->ability,
        'kind' => 'validate',
        'input' => $inputSpec,
        'valid' => $exceptionClass === null ? $validator->isValid() : false,
        'error_mask' => $errorMask,
        'num_errors' => $validator->numErrors(),
        'errors' => $errors,
        'mutated_data' => $data,
        'exception' => $exceptionClass,
    ];
}

/**
 * @return array<string, mixed>
 */
function runJsonPointerCase(object $case): array
{
    $pointer = new JsonPointer($case->input);
    if (isset($case->append) && is_array($case->append)) {
        foreach ($case->append as $segment) {
            $pointer = $pointer->withAppendedPath($segment);
        }
    }

    return [
        'id' => $case->id,
        'ability' => $case->ability,
        'kind' => 'json_pointer',
        'input' => [
            'pointer' => $case->input,
            'append' => $case->append ?? [],
        ],
        'filename' => $pointer->getFilename(),
        'property_paths' => $pointer->getPropertyPaths(),
        'property_path_string' => $pointer->getPropertyPathAsString(),
        'as_string' => (string) $pointer,
    ];
}

/**
 * @return array<string, mixed>
 */
function runUriResolveCase(object $case): array
{
    $resolver = new UriResolver();
    $resolved = $resolver->resolve($case->uri, $case->base ?? null);
    $parsed = $resolver->parse($resolved);

    return [
        'id' => $case->id,
        'ability' => $case->ability,
        'kind' => 'uri_resolve',
        'input' => [
            'uri' => $case->uri,
            'base' => $case->base ?? null,
        ],
        'resolved' => $resolved,
        'scheme' => $parsed['scheme'] ?? null,
        'authority' => $parsed['authority'] ?? null,
        'path' => $parsed['path'] ?? null,
        'query' => $parsed['query'] ?? null,
        'fragment' => $parsed['fragment'] ?? null,
    ];
}
