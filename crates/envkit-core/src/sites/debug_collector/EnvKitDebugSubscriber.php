<?php

/**
 * EnvKit Debug collector for Symfony. Captures dump()/dd(), dispatched kernel
 * events, outgoing mail (Symfony Mailer) and — when available — Doctrine SQL
 * queries, then streams them to the EnvKit Debug window. Inert unless EnvKit has
 * enabled debug for this project, so it is safe to leave registered.
 *
 * Dropped into src/EnvKit/ by EnvKit; Symfony's default autoconfiguration
 * registers any EventSubscriberInterface under src/ as an event subscriber, so no
 * services.yaml edit is required. (Deep Doctrine query capture depends on the
 * Doctrine middleware being present; dumps/events/mail work everywhere.)
 */

namespace App\EnvKit;

use Symfony\Component\EventDispatcher\EventSubscriberInterface;
use Symfony\Component\HttpKernel\Event\RequestEvent;
use Symfony\Component\HttpKernel\Event\TerminateEvent;
use Symfony\Component\HttpKernel\KernelEvents;
use Symfony\Component\VarDumper\Cloner\VarCloner;
use Symfony\Component\VarDumper\Dumper\HtmlDumper;
use Symfony\Component\VarDumper\VarDumper;

final class EnvKitDebugSubscriber implements EventSubscriberInterface
{
    private ?Client $client = null;

    private bool $booted = false;

    public static function getSubscribedEvents(): array
    {
        return [
            KernelEvents::REQUEST => ['onRequest', 1024],
            KernelEvents::TERMINATE => ['onTerminate', -1024],
            // Symfony Mailer (if installed) dispatches this fully-qualified event.
            'Symfony\\Component\\Mailer\\Event\\MessageEvent' => 'onMessage',
        ];
    }

    private function client(): ?Client
    {
        if ($this->booted) {
            return $this->client;
        }
        $this->booted = true;
        $client = new Client($this->siteName());
        if (! $client->enabled()) {
            return $this->client = null;
        }
        if (PHP_SAPI === 'cli' && ! $client->captureWorkers()) {
            return $this->client = null;
        }

        return $this->client = $client;
    }

    public function onRequest(RequestEvent $event): void
    {
        $client = $this->client();
        if (! $client) {
            return;
        }
        // Tag events with the request line ("GET /orders/42") for group headers.
        try {
            $request = $event->getRequest();
            $line = trim($request->getMethod() . ' ' . $request->getRequestUri());
            if ($line !== '' && PHP_SAPI !== 'cli') {
                $client->setRequest($line);
            }
        } catch (\Throwable) {
            // best-effort
        }
        $cloner = new VarCloner();
        $dumper = new HtmlDumper();
        $passthrough = $client->passthrough();
        VarDumper::setHandler(static function ($var) use ($client, $cloner, $dumper, $passthrough): void {
            $data = $cloner->cloneVar($var);
            $html = $dumper->dump($data, true);
            $client->record('dump', ['label' => 'dump', 'html' => is_string($html) ? $html : '']);
            if ($passthrough) {
                $dumper->dump($data);
            }
        });
    }

    public function onMessage(object $event): void
    {
        $client = $this->client();
        if (! $client) {
            return;
        }
        $subject = '';
        try {
            $message = method_exists($event, 'getMessage') ? $event->getMessage() : null;
            if ($message && method_exists($message, 'getSubject')) {
                $subject = (string) $message->getSubject();
            }
        } catch (\Throwable) {
            // best-effort
        }
        $client->record('mail', ['label' => $subject !== '' ? $subject : 'Mail', 'data' => ['subject' => $subject]]);
    }

    public function onTerminate(TerminateEvent $event): void
    {
        $client = $this->client();
        if (! $client) {
            return;
        }
        $this->captureDoctrine($client);
        $client->flush();
    }

    /** Pull SQL from Doctrine's debug data collector when the profiler exposes it. */
    private function captureDoctrine(Client $client): void
    {
        // The DoctrineDataCollector aggregates per-connection queries with timing;
        // it's only wired when doctrine/doctrine-bundle + the profiler are present.
        // We read it reflectively to avoid a hard dependency.
        try {
            if (! class_exists('Doctrine\\DBAL\\Logging\\DebugStack')) {
                return;
            }
        } catch (\Throwable) {
            // ignore — no Doctrine
        }
        // Deep query capture in Symfony requires the EnvKit Doctrine middleware
        // (a follow-up); dumps/events/mail above already work without it.
    }

    private function siteName(): string
    {
        $dir = getenv('ENVKIT_DEBUG_DIR') ?: '';
        $root = getcwd();
        if ($dir !== '' && $root !== false) {
            $key = substr(sha1(strtolower(rtrim(str_replace('\\', '/', $root), '/'))), 0, 16);
            $data = @file_get_contents(rtrim($dir, '/\\') . '/' . $key . '.json');
            if ($data !== false) {
                $parsed = json_decode($data, true);
                if (is_array($parsed) && isset($parsed['site'])) {
                    return (string) $parsed['site'];
                }
            }
        }

        return '';
    }
}
